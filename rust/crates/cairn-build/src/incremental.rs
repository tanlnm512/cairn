//! Incremental graft: per-file delete+reinsert with resolver repair, plus
//! change detection (git listings unioned with stat drift) and boot catch-up.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};

use rusqlite::{Connection, OptionalExtension as _, params};
use serde::{Deserialize, Serialize};

use crate::builder::{IdGen, RepoEdges, insert_parse_error, insert_parsed_file};
use crate::links::{
    Layout, LinkCounts, is_machine_path, is_windows_path, names_in, stored_imports,
};
use crate::parse_dispatch;
use crate::resolver::declared_types;
use crate::scanner;
use crate::scanner::FileClassifier;
use crate::state::RepoRoots;
use crate::timefmt::mtime_f64;

/// Counts and failures of one reindex pass.
#[derive(Debug, Clone, Default)]
pub struct ReindexResult {
    pub reindexed: usize,
    pub deleted: usize,
    /// Per-file failures (unreadable or unparseable files), one per path.
    pub errors: Vec<String>,
    /// Store-level faults (transaction, commit, resolver, imports, vec0).
    pub fatal: Vec<String>,
    /// Existing files the scan refuses that the graph never held.
    pub skipped_excluded: Vec<String>,
    /// Ids of the symbols inserted for files whose content changed (post-commit).
    pub reindexed_symbol_ids: Vec<String>,
    /// Model stamps of the embedding rows the delete legs removed.
    pub dropped_embedding_models: Vec<String>,
    /// Reindexed symbols still lacking a current-model vector once the
    /// debt step ran (`reindex_with_embeddings`, `repair_drift`).
    pub symbols_awaiting_embed: usize,
    /// Zero when the pass replaced no file.
    pub links: LinkCounts,
}

/// Summary of one `incremental_update` pass.
#[derive(Debug, Clone, Default)]
pub struct UpdateSummary {
    pub repos_scanned: usize,
    pub files_reindexed: usize,
    pub files_deleted: usize,
    /// Detection failures and per-file reindex failures.
    pub errors: Vec<String>,
    /// Store-level faults of the reindex.
    pub fatal: Vec<String>,
    /// Existing files the scan refuses that the graph never held.
    pub skipped_excluded: Vec<String>,
    /// Symbols whose embeddings the reindex dropped and that still lack a
    /// current-model row (0 when a real backend re-embedded them).
    pub symbols_awaiting_embed: usize,
    /// Zero when the pass replaced no file.
    pub links: LinkCounts,
}

/// Reindex absolute paths (edit, create, or delete) and repair the graph, so that it equals a
/// fresh build of the same files. Files parsed again only for their links are not counted.
/// The files of a pass that stopped early are finished too, whether or not `paths` names them.
pub fn reindex_paths(conn: &mut Connection, workspace: &str, paths: &[String]) -> ReindexResult {
    let ids = match IdGen::continuing(conn) {
        Ok(ids) => ids,
        Err(e) => {
            return ReindexResult {
                fatal: vec![e],
                ..ReindexResult::default()
            };
        }
    };
    let mut pass = Pass::new(conn, workspace, ids);
    let unfinished = pass.take_up_unfinished_files();
    for path in paths.iter().filter(|path| !unfinished.contains(path)) {
        pass.replace_file(path, false);
    }
    for path in &unfinished {
        pass.finish_file(path);
    }
    if pass.replaced.is_empty() {
        return pass.finish();
    }
    let importers = pass.importers_of_moved_files();
    pass.parse_again("importers", importers);
    pass.relink();
    let uncovered = pass.files_the_overlay_gave_up().map_err(|e| e.to_string());
    if uncovered.as_ref().is_ok_and(Vec::is_empty) {
        return pass.finish();
    }
    pass.parse_again("scip", uncovered);
    pass.relink();
    pass.finish()
}

/// One reindex: the replaced files and what they leave for the resolve steps.
struct Pass<'a> {
    conn: &'a mut Connection,
    workspace: &'a str,
    ids: IdGen,
    result: ReindexResult,
    /// Queued signals grouped by repo (insertion-ordered) for the batched resolver re-run.
    repo_edges: RepoEdges,
    /// Names whose global candidate count changed, for incoming-edge repair.
    changed_target_names: BTreeSet<String>,
    /// Types that changed or got other parents, which decides where an inherited member is found.
    changed_types: BTreeSet<String>,
    /// Repositories whose import edges are rebuilt: those of a replaced file and
    /// those that lost an edge into one.
    import_edge_repos: BTreeSet<String>,
    /// Source files that joined or left the graph, by absolute path.
    moved_files: Vec<PathBuf>,
    grafted_file_ids: HashSet<String>,
    /// The files replaced by a committed leg, by their key in the store.
    replaced: BTreeMap<String, ReplacedFile>,
    replaced_repos: Vec<String>,
    /// A SCIP index is configured, so sync answers for the SCIP edges.
    has_overlay: bool,
    /// Repository roots, each resolved once per pass.
    roots: RepoRoots,
    /// Files that fail to parse in this pass although it needs them parsed again.
    failed: Vec<ReplacedFile>,
    /// The unfinished files, by key, that this pass cannot finish: this workspace does not hold
    /// them, or they still hold what failed before.
    waiting: BTreeMap<String, ReplacedFile>,
    /// The scan's eligibility rules, each repository's filters loaded once per pass.
    classifier: FileClassifier,
    seen_excluded: HashSet<String>,
}

impl<'a> Pass<'a> {
    fn new(conn: &'a mut Connection, workspace: &'a str, ids: IdGen) -> Self {
        Self {
            conn,
            workspace,
            ids,
            result: ReindexResult::default(),
            repo_edges: Vec::new(),
            changed_target_names: BTreeSet::new(),
            changed_types: BTreeSet::new(),
            import_edge_repos: BTreeSet::new(),
            moved_files: Vec::new(),
            grafted_file_ids: HashSet::new(),
            replaced: BTreeMap::new(),
            replaced_repos: Vec::new(),
            has_overlay: false,
            roots: RepoRoots::default(),
            failed: Vec::new(),
            waiting: BTreeMap::new(),
            classifier: FileClassifier::default(),
            seen_excluded: HashSet::new(),
        }
    }

    /// Take over what a pass that stopped early left behind; returns the paths of its files.
    /// Files that this pass cannot finish wait for one that can.
    fn take_up_unfinished_files(&mut self) -> Vec<String> {
        let mut paths = Vec::new();
        for mut file in unfinished_files(self.conn) {
            let path = self.roots.path_of(self.workspace, &file.repo, &file.path);
            let Some(path) = path.filter(|path| !file.fails_again(path)) else {
                self.waiting.insert(file.key(), file);
                continue;
            };
            file.failed_content = None;
            // A vector stored since then may have taken the row id over.
            file.vec_rows.retain(|(_, rowid)| {
                self.conn
                    .query_row("SELECT 1 FROM embeddings WHERE rowid = ?", [rowid], |_| {
                        Ok(())
                    })
                    .is_err()
            });
            paths.push(path.to_string_lossy().into_owned());
            self.changed_target_names.extend(file.names.iter().cloned());
            self.changed_types.extend(file.names.iter().cloned());
            self.moved_files.push(path);
            self.replaced_repos.push(file.repo.clone());
            self.replaced.insert(file.key(), file);
        }
        paths
    }

    /// Replace a file of a pass that stopped early; one that is gone from disk and graph
    /// counts as deleted.
    fn finish_file(&mut self, path: &str) {
        let settled = |r: &ReindexResult| {
            [
                r.reindexed,
                r.deleted,
                r.skipped_excluded.len(),
                r.errors.len(),
                r.fatal.len(),
            ]
        };
        let before = settled(&self.result);
        self.replace_file(path, true);
        if settled(&self.result) == before {
            self.result.deleted += 1;
        }
    }

    /// Replace the rows of one file with what the disk holds now. An unchanged
    /// tracked file is left alone unless `even_unchanged`.
    fn replace_file(&mut self, abs_path: &str, even_unchanged: bool) {
        let Pass {
            conn,
            workspace,
            ids,
            result,
            repo_edges,
            changed_target_names,
            changed_types,
            import_edge_repos,
            moved_files,
            grafted_file_ids,
            replaced,
            replaced_repos,
            failed,
            roots,
            classifier,
            seen_excluded,
            ..
        } = self;
        let Some((repo, rel_to_repo)) = roots.place_of(workspace, abs_path) else {
            return;
        };
        let counted = (result.reindexed, result.deleted);
        // A path gone from disk may still be filed under a nested repository
        // that discovery no longer lists.
        let mut placements = vec![(repo.clone(), rel_to_repo.clone())];
        if !Path::new(abs_path).exists() {
            placements.extend(nested_placements(conn, &repo, &rel_to_repo));
        }
        for (placement, rel) in placements {
            for repo in crate::state::stored_repo_ids(conn, workspace, &placement) {
                let tracked = find_tracked_file_row(conn, abs_path, &repo, &rel);
                let (stored_repo, stored_path, file_id, stored_hash) = match &tracked {
                    Some(row) => (
                        row.1.clone(),
                        row.2.clone(),
                        Some(row.0.clone()),
                        row.3.as_deref(),
                    ),
                    None => (repo.clone(), rel.clone(), None, None),
                };

                // The scan's eligibility rules apply to every candidate: a file
                // the scan would not index never enters the graph.
                let mut indexable = true;
                if source_suffix(abs_path).is_some()
                    && Path::new(abs_path).exists()
                    && let Some(root) = roots.root_of(workspace, &repo)
                {
                    match classifier.decide(Path::new(abs_path), &root) {
                        Ok(Some((ok, _))) => indexable = ok,
                        // Outside the repository root the scan has no say.
                        Ok(None) => {}
                        Err(e) => {
                            record_failure(conn, ids, &stored_repo, &rel, abs_path, &e, result);
                            continue;
                        }
                    }
                }

                let is_unchanged = indexable
                    && stored_hash
                        .filter(|h| !h.is_empty())
                        .is_some_and(|stored_hash| {
                            scanner::file_sha256(Path::new(abs_path))
                                .is_ok_and(|current| current == stored_hash)
                        });
                // An unchanged tracked file keeps its rows, ids, and embeddings.
                if !even_unchanged
                    && is_unchanged
                    && let Some(fid) = file_id.as_deref()
                    && let Ok(st) = std::fs::metadata(abs_path)
                {
                    refresh_stat_row(conn, fid, &st);
                    continue;
                }

                let mut deleted_names: HashSet<String> = HashSet::new();
                if let Some(fid) = &file_id
                    && let Ok(mut stmt) = conn
                        .prepare("SELECT name FROM symbols WHERE file_id = ? AND name IS NOT NULL")
                {
                    let rows = stmt.query_map([fid], |r| r.get::<_, String>(0));
                    if let Ok(rows) = rows {
                        for name in rows.flatten() {
                            deleted_names.insert(name);
                        }
                    }
                }

                let tx = match conn.transaction() {
                    Ok(tx) => tx,
                    Err(e) => {
                        result.fatal.push(format!("{abs_path}: {e}"));
                        continue;
                    }
                };

                let mut owed = ReplacedFile::new(&stored_repo, &rel);
                if let Some(earlier) = replaced.get(&owed.key()) {
                    owed = earlier.clone();
                }
                owed.names.extend(deleted_names.iter().cloned());
                let keeps_embeddings = is_unchanged && is_parsed(abs_path);
                owed.content_changed |= !keeps_embeddings;
                let mut embedded: Vec<(String, SymbolPlace)> = Vec::new();

                let types_before = file_id
                    .as_ref()
                    .map(|fid| declared_types(&tx, fid))
                    .unwrap_or_default();
                // A pass that stopped after replacing the file left its types unchecked.
                if replaced.contains_key(&owed.key()) {
                    changed_types.extend(types_before.keys().cloned());
                }

                // Keep each file replacement atomic: the whole delete leg plus the
                // re-parse insert commit together or roll back together.
                if let Some(fid) = &file_id {
                    // Must run before the backfill nulls target_id: it decides which
                    // consumer repos join the imports refresh below.
                    let mut failed: Option<String> = None;
                    match crate::resolver::repos_importing(&tx, fid) {
                        Ok(repos) => import_edge_repos.extend(repos),
                        Err(e) => failed = Some(e.to_string()),
                    }
                    if let Ok(mut stmt) = tx.prepare(
                        "SELECT MIN(e.id) FROM edges e JOIN symbols s ON s.id = e.source_id
                         WHERE e.source = 'scip' AND s.file_id != ?1
                           AND e.target_id IN (SELECT id FROM symbols WHERE file_id = ?1)
                         GROUP BY s.file_id",
                    ) && let Ok(rows) = stmt.query_map([fid], |r| r.get::<_, String>(0))
                    {
                        owed.overlay_probes.extend(rows.flatten());
                    }
                    let legs: [(&str, &str); 4] = [
                        (
                            "DELETE FROM edges WHERE source_id IN (SELECT id FROM symbols WHERE file_id = ?)",
                            fid,
                        ),
                        (
                            "UPDATE imports SET resolved_symbol_id = NULL WHERE resolved_symbol_id IN (SELECT id FROM symbols WHERE file_id = ?)",
                            fid,
                        ),
                        ("DELETE FROM imports WHERE file_id = ?", fid),
                        ("DELETE FROM rationale WHERE file_id = ?", fid),
                    ];
                    for (sql, param) in legs {
                        if let Err(e) = tx.execute(sql, [param]) {
                            failed = Some(e.to_string());
                            break;
                        }
                    }
                    // Backfill names before nulling targets so repair can find them.
                    if failed.is_none() {
                        let backfill = "UPDATE edges SET \
                  target_name = COALESCE(target_name, \
                    (SELECT name FROM symbols WHERE id = edges.target_id)), \
                  target_id = NULL, resolution = 'unresolved', resolution_basis = NULL \
                  WHERE target_id IN (SELECT id FROM symbols WHERE file_id = ?)";
                        if let Err(e) = tx.execute(backfill, [fid]) {
                            failed = Some(e.to_string());
                        }
                    }
                    // Embedding rows FK-reference symbols(id); clear them BEFORE the
                    // symbol delete or the FK blocks it. Kept ones wait for the new
                    // symbols, which the FK allows until the commit.
                    if failed.is_none() {
                        let cleared = if keeps_embeddings {
                            tx.execute_batch("PRAGMA defer_foreign_keys = ON")
                                .and_then(|()| symbol_places(&tx, fid))
                                .map(|symbols| embedded = symbols)
                        } else {
                            delete_embeddings(&tx, "SELECT id FROM symbols WHERE file_id = ?", fid)
                                .map(|rowids| owed.vec_rows.extend(rowids))
                        };
                        if let Err(e) = cleared {
                            failed = Some(e.to_string());
                        }
                    }
                    // Parse errors are filed per repository: the same relative
                    // path in another repo keeps its rows.
                    let fid = fid.as_str();
                    for (sql, params) in [
                        ("DELETE FROM symbols WHERE file_id = ?", vec![fid]),
                        (
                            "DELETE FROM parse_errors WHERE file_path = ? AND repo_id = ?",
                            vec![stored_path.as_str(), stored_repo.as_str()],
                        ),
                        ("DELETE FROM files WHERE id = ?", vec![fid]),
                    ] {
                        if failed.is_none()
                            && let Err(e) = tx.execute(sql, rusqlite::params_from_iter(params))
                        {
                            failed = Some(e.to_string());
                        }
                    }
                    if let Some(e) = failed {
                        drop(tx);
                        result.fatal.push(format!("{abs_path}: {e}"));
                        continue;
                    }
                }

                // Check if file still exists on disk.
                if !Path::new(abs_path).exists() {
                    // Only a tracked file counts as deleted; a ghost path never in the
                    // DB is a no-op.
                    if file_id.is_some() {
                        result.deleted += 1;
                        changed_target_names.extend(deleted_names);
                        changed_types.extend(types_before.into_keys());
                        moved_files.push(PathBuf::from(abs_path));
                        replaced_repos.push(stored_repo.clone());
                        if let Err(e) = owed.commit(tx, replaced) {
                            result.fatal.push(format!("{abs_path}: {e}"));
                        }
                    }
                    continue;
                }

                let Some(suffix) = source_suffix(abs_path) else {
                    if file_id.is_some() {
                        let _ = owed.commit(tx, replaced);
                    }
                    continue;
                };
                // A file the scan refuses leaves the graph when tracked and is
                // only named when the graph never held it.
                let language = scanner::resolve_file_language(&suffix, Path::new(abs_path));
                if !indexable || !cairn_parse::registry::is_language_available(&language) {
                    if file_id.is_some() {
                        result.deleted += 1;
                        changed_target_names.extend(deleted_names);
                        changed_types.extend(types_before.into_keys());
                        moved_files.push(PathBuf::from(abs_path));
                        replaced_repos.push(stored_repo.clone());
                        if let Err(e) = owed.commit(tx, replaced) {
                            result.fatal.push(format!("{abs_path}: {e}"));
                        }
                    } else {
                        report_once(
                            &mut result.skipped_excluded,
                            seen_excluded,
                            abs_path.to_string(),
                        );
                    }
                    continue;
                }

                let outcome = run_graft_leg(
                    &tx,
                    ids,
                    &stored_repo,
                    &rel,
                    abs_path,
                    &language,
                    repo_edges,
                );
                match outcome {
                    Ok(new_file_id) => {
                        result.reindexed += 1;
                        let mut changed_names = deleted_names;
                        if let Some(new_fid) = &new_file_id
                            && let Ok(mut stmt) =
                                tx.prepare("SELECT DISTINCT name FROM symbols WHERE file_id = ?")
                        {
                            let rows = stmt.query_map([new_fid], |r| r.get::<_, String>(0));
                            if let Ok(rows) = rows {
                                for name in rows.flatten() {
                                    changed_names.insert(name);
                                }
                            }
                        }
                        if let Some(new_fid) = &new_file_id {
                            let types = declared_types(&tx, new_fid);
                            changed_types
                                .extend(crate::resolver::changed_types(types_before, types));
                            grafted_file_ids.insert(new_fid.clone());
                        }
                        if file_id.is_none() {
                            moved_files.push(PathBuf::from(abs_path));
                        }
                        changed_target_names.extend(changed_names);
                        let moved = move_embeddings(&tx, embedded, new_file_id.as_deref())
                            .map(|rowids| owed.vec_rows.extend(rowids));
                        let content_changed = owed.content_changed;
                        let committed = moved
                            .map_err(|e| e.to_string())
                            .and_then(|()| owed.commit(tx, replaced));
                        match committed {
                            Ok(()) => {
                                import_edge_repos.insert(stored_repo.clone());
                                replaced_repos.push(stored_repo.clone());
                                if content_changed
                                    && let Some(new_fid) = &new_file_id
                                    && let Ok(mut stmt) =
                                        conn.prepare("SELECT id FROM symbols WHERE file_id = ?")
                                {
                                    let rows = stmt.query_map([new_fid], |r| r.get::<_, String>(0));
                                    if let Ok(rows) = rows {
                                        result.reindexed_symbol_ids.extend(rows.flatten());
                                    }
                                }
                            }
                            Err(e) => result.fatal.push(format!("{abs_path}: {e}")),
                        }
                    }
                    Err(e) => {
                        drop(tx);
                        record_failure(conn, ids, &stored_repo, &rel, abs_path, &e, result);
                        if even_unchanged {
                            failed.push(ReplacedFile {
                                failed_content: Some(content_hash(Path::new(abs_path))),
                                ..ReplacedFile::new(&stored_repo, &rel)
                            });
                        }
                    }
                }
            }
        }
        // One path counts once however many ids the store files it under.
        result.reindexed = counted.0 + usize::from(result.reindexed > counted.0);
        result.deleted = counted.1 + usize::from(result.deleted > counted.1);
    }

    /// Replace files whose own content did not change; they stay out of the counts. A file that
    /// this workspace does not hold is left for a workspace that does.
    fn parse_again(&mut self, reason: &str, files: Result<Vec<StoredFile>, String>) {
        let counted = (self.result.reindexed, self.result.deleted);
        match files {
            Ok(files) => {
                for (repo, path) in files {
                    match self.roots.path_of(self.workspace, &repo, &path) {
                        Some(path) => self.replace_file(&path.to_string_lossy(), true),
                        None => self.leave_unfinished(ReplacedFile::new(&repo, &path)),
                    }
                }
            }
            Err(e) => self.result.fatal.push(format!("{reason}: {e}")),
        }
        (self.result.reindexed, self.result.deleted) = counted;
    }

    fn leave_unfinished(&mut self, file: ReplacedFile) {
        // The record of a stopped pass says more than this one.
        if self.waiting.contains_key(&file.key()) {
            return;
        }
        if let Err(e) = file.record(self.conn) {
            self.result.fatal.push(format!("{}: {e}", file.key()));
        }
        self.waiting.insert(file.key(), file);
    }

    /// Unreplaced files with an import that a moved file may satisfy: the parser
    /// checks relative imports against the disk, so what it stored may be outdated.
    fn importers_of_moved_files(&mut self) -> Result<Vec<StoredFile>, String> {
        if self.moved_files.is_empty() {
            return Ok(Vec::new());
        }
        let layout = Layout::read(self.conn, self.workspace)?;
        let mut moved: HashSet<PathBuf> = HashSet::new();
        let mut moved_places: HashSet<PathBuf> = HashSet::new();
        for path in &self.moved_files {
            let canonical = canonical_where_it_exists(path);
            if let Some(place) = layout.portable_module(&canonical.to_string_lossy()) {
                moved_places.insert(module_key(Path::new(place.trim_start_matches('/'))));
            }
            moved.insert(module_key(path));
            moved.insert(module_key(&canonical));
        }
        // An import stored before the workspace moved still names the old folder.
        let is_from_elsewhere =
            |module: &str| is_machine_path(module) && layout.portable_module(module).is_none();
        let mut canonical_roots: HashMap<String, PathBuf> = HashMap::new();
        let mut importers: BTreeSet<StoredFile> = BTreeSet::new();
        for import in stored_imports(self.conn).map_err(|e| e.to_string())? {
            if self.grafted_file_ids.contains(&import.file_id) {
                continue;
            }
            let root = self.roots.root_of(self.workspace, &import.repo);
            // Without a folder on disk the repository is known by its id, like a stored module.
            let canonical_root = canonical_roots
                .entry(import.repo.clone())
                .or_insert_with(|| match &root {
                    Some(root) => root.canonicalize().unwrap_or_else(|_| root.clone()),
                    None => PathBuf::from(&import.repo),
                });
            let importer = canonical_root.join(&import.path);
            let folder = importer.parent().unwrap_or(canonical_root);
            let file = layout
                .locate(&import.module)
                .unwrap_or_else(|| folder.join(&import.module));
            let key = module_key(&file);
            let names_moved_file = moved.contains(&key)
                || moved_places.contains(&key)
                || (is_from_elsewhere(&import.module) && ends_in_any(&key, &moved_places));
            if names_moved_file && root.is_none_or(|root| root.join(&import.path).exists()) {
                importers.insert((import.repo, import.path));
            }
        }
        Ok(importers.into_iter().collect())
    }

    /// Files that still hold links of a SCIP index the overlay no longer applies
    /// to them; parsing them again brings their own links back.
    fn files_the_overlay_gave_up(&mut self) -> rusqlite::Result<Vec<StoredFile>> {
        if !self.has_overlay {
            return Ok(Vec::new());
        }
        let place = |r: &rusqlite::Row| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?));
        let mut unfit = self.conn.prepare(
            "SELECT DISTINCT f.repo_id, f.path FROM skipped_files k
             JOIN files f ON f.repo_id = k.repo_id AND f.path = k.path
             WHERE k.reason = ?1 AND EXISTS (
               SELECT 1 FROM edges e JOIN symbols s ON s.id = e.source_id
               WHERE s.file_id = f.id AND e.source = 'scip')",
        )?;
        let mut places: BTreeSet<StoredFile> = unfit
            .query_map([SKIP_JOIN_ANOMALY], place)?
            .collect::<rusqlite::Result<_>>()?;
        // A document whose every link lost its target leaves no skip row.
        let mut kept = self.conn.prepare(
            "SELECT f.repo_id, f.path FROM edges e JOIN symbols s ON s.id = e.source_id
             JOIN files f ON f.id = s.file_id WHERE e.id = ?",
        )?;
        for edge in self.replaced.values().flat_map(|file| &file.overlay_probes) {
            places.extend(kept.query_row([edge], place).optional()?);
        }
        Ok(places.into_iter().collect())
    }

    /// Bring every link up to date with the files replaced since the last call.
    fn relink(&mut self) {
        for (repo, edges_by_file) in std::mem::take(&mut self.repo_edges) {
            if let Err(e) = crate::resolver::resolve_repo_edges(self.conn, &repo, &edges_by_file) {
                self.result.fatal.push(format!("resolver/{repo}: {e}"));
            }
        }
        if let Err(e) = self.repair_links_by_name() {
            self.result.fatal.push(format!("repair: {e}"));
        }
        // After the repair, which binds calls with a declared type by name too.
        if let Err(e) = crate::resolver::resolve_declared_calls(self.conn, self.workspace, &[]) {
            self.result.fatal.push(format!("declared types: {e}"));
        }
        if let Err(e) = self.rebuild_import_edges() {
            self.result.fatal.push(format!("imports-edges: {e}"));
        }

        // The delete leg removed the replaced files' overlay edges and demoted
        // the overlay edges into them; the configured indexes are re-applied over
        // the rebuilt symbols, never regenerated.
        self.replaced_repos.sort();
        self.replaced_repos.dedup();
        self.has_overlay = crate::builder::apply_scip_overlay(
            self.conn,
            self.workspace,
            &self.replaced_repos,
            false,
            &mut |_| {},
        )
        .is_some();
        match crate::links::rebuild(self.conn, self.workspace) {
            Ok(links) => self.result.links = links,
            Err(e) => self.result.fatal.push(format!("inferred links: {e}")),
        }
    }

    /// Resolve the unreplaced edges again whose verdict the replaced files may have changed.
    fn repair_links_by_name(&mut self) -> rusqlite::Result<()> {
        let mut names = std::mem::take(&mut self.changed_target_names);
        names.extend(import_aliases_of(self.conn, &names)?);
        let types = std::mem::take(&mut self.changed_types);
        let names: Vec<&str> = names.iter().map(String::as_str).collect();
        crate::resolver::repair_edges(self.conn, &names, &types).map(|_| ())
    }

    fn rebuild_import_edges(&mut self) -> Result<(), String> {
        let repos = std::mem::take(&mut self.import_edge_repos);
        let tx = self.conn.transaction().map_err(|e| e.to_string())?;
        if self.moved_files.is_empty() {
            for repo in &repos {
                crate::builder::materialize_import_edges(&tx, &mut self.ids, Some(repo))?;
            }
        } else {
            // An import names a module by its suffix, so a file that joins or
            // leaves can settle or blur an import of any repository.
            crate::builder::materialize_import_edges(&tx, &mut self.ids, None)?;
        }
        tx.commit().map_err(|e| e.to_string())
    }

    /// Keep the records of the files that failed, for a pass that finds other content in them.
    fn keep_failed_files_open(&mut self) {
        for file in std::mem::take(&mut self.failed) {
            let key = file.key();
            let earlier = self.replaced.remove(&key);
            let mut open = earlier
                .or_else(|| self.waiting.remove(&key))
                .unwrap_or_else(|| ReplacedFile::new(&file.repo, &file.path));
            open.failed_content = file.failed_content;
            if let Err(e) = open.record(self.conn) {
                self.result.fatal.push(format!("{key}: {e}"));
            }
            self.waiting.insert(key, open);
        }
    }

    fn finish(mut self) -> ReindexResult {
        let is_any_replaced = !self.replaced.is_empty();
        let doomed_vec_rows: Vec<(String, i64)> = self
            .replaced
            .values()
            .flat_map(|file| file.vec_rows.iter().cloned())
            .collect();
        self.keep_failed_files_open();
        let Pass {
            conn,
            mut result,
            replaced,
            ..
        } = self;
        // Stale vec0 rows would pair a reused embeddings rowid with an
        // unrelated vector.
        let mut by_model: HashMap<&str, Vec<i64>> = HashMap::new();
        for (model, rowid) in &doomed_vec_rows {
            by_model.entry(model.as_str()).or_default().push(*rowid);
        }
        for (model, rowids) in by_model {
            if let Err(e) = cairn_store::vec0::delete_index_rows(conn, model, &rowids) {
                result.fatal.push(format!("vec0/{model}: {e}"));
            }
        }
        result.dropped_embedding_models = doomed_vec_rows
            .iter()
            .map(|(model, _)| model.clone())
            .collect();
        if !is_any_replaced {
            return result;
        }
        crate::state::mark_closure_stale(conn);
        crate::state::mark_derived_stale(conn);
        if result.fatal.is_empty()
            && let Err(e) = crate::state::clear_closure_flags(conn, replaced.keys())
        {
            result.fatal.push(format!("unfinished files: {e}"));
        }
        result
    }
}

/// Starts the keys of the `closure_state` rows that name files whose links are not up to date yet.
const UNFINISHED: &str = "unfinished_sync:";

/// What the link steps need to know about a replaced file that the graph no longer tells. It is
/// stored with the replacement, so that a later pass can finish one that stopped in between.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct ReplacedFile {
    repo: String,
    path: String,
    /// Names of the symbols it had.
    names: BTreeSet<String>,
    /// One SCIP edge into it for each other file that has any; the overlay
    /// replaces all SCIP edges of a file or none.
    overlay_probes: BTreeSet<String>,
    /// (model, rowid) of its deleted embedding rows; their vec0 mirrors must go
    /// with them.
    vec_rows: Vec<(String, i64)>,
    /// Its symbols need new embeddings.
    content_changed: bool,
    /// Hash of the content that could not be parsed again, empty when it could not be read. A
    /// pass over the same content would only fail once more.
    failed_content: Option<String>,
}

impl ReplacedFile {
    fn new(repo: &str, path: &str) -> Self {
        Self {
            repo: repo.to_string(),
            path: path.to_string(),
            ..Self::default()
        }
    }

    fn fails_again(&self, path: &Path) -> bool {
        let failed = self.failed_content.as_ref();
        failed.is_some_and(|content| path.exists() && *content == content_hash(path))
    }

    fn key(&self) -> String {
        format!("{UNFINISHED}{}/{}", self.repo, self.path)
    }

    fn record(&self, conn: &Connection) -> Result<(), String> {
        let record = serde_json::to_string(self).map_err(|e| e.to_string())?;
        crate::state::set_closure_flag(conn, &self.key(), &record)
    }

    /// Commit the replacement together with this record of it.
    fn commit(
        self,
        tx: rusqlite::Transaction<'_>,
        replaced: &mut BTreeMap<String, ReplacedFile>,
    ) -> Result<(), String> {
        self.record(&tx)?;
        tx.commit().map_err(|e| e.to_string())?;
        replaced.insert(self.key(), self);
        Ok(())
    }
}

/// Empty for a file that cannot be read.
fn content_hash(path: &Path) -> String {
    scanner::file_sha256(path).unwrap_or_default()
}

/// The files that passes left without bringing the links up to date.
fn unfinished_files(conn: &Connection) -> Vec<ReplacedFile> {
    let Ok(mut stmt) = conn.prepare(
        "SELECT value FROM closure_state WHERE substr(key, 1, length(?1)) = ?1 ORDER BY key",
    ) else {
        return Vec::new();
    };
    stmt.query_map([UNFINISHED], |r| r.get::<_, String>(0))
        .map(|rows| {
            rows.flatten()
                .filter_map(|record| serde_json::from_str(&record).ok())
                .collect()
        })
        .unwrap_or_default()
}

/// The skip reason of a file whose SCIP document no longer fits its source.
const SKIP_JOIN_ANOMALY: &str = "scip_join_anomaly";

/// Repository id and path in it.
type StoredFile = (String, String);

/// The path a module is known by, without source suffixes or a final `index`,
/// so that an import and the file it means give the same key.
fn module_key(path: &Path) -> PathBuf {
    let mut key = scanner::normalize_lexical(path);
    while key
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext == "d" || scanner::extension_language(&format!(".{ext}")).is_some())
    {
        key.set_extension("");
    }
    if key.file_name().is_some_and(|name| name == "index") {
        key.pop();
    }
    key
}

/// The path as the parser spells a module and the layout a root: canonical as far as it exists.
fn canonical_where_it_exists(path: &Path) -> PathBuf {
    let existing = path
        .ancestors()
        .find_map(|folder| Some((folder, folder.canonicalize().ok()?)));
    let Some((folder, canonical)) = existing else {
        return path.to_path_buf();
    };
    match path.strip_prefix(folder) {
        Ok(below) if !below.as_os_str().is_empty() => canonical.join(below),
        _ => canonical,
    }
}

/// Whether one of `places` is the end of `path`.
fn ends_in_any(path: &Path, places: &HashSet<PathBuf>) -> bool {
    let mut rest = path.components();
    while rest.next().is_some() {
        if places.contains(rest.as_path()) {
            return true;
        }
    }
    false
}

/// Local names of imports that end in one of `names`: a call by such an alias
/// is stored under the alias alone.
fn import_aliases_of(conn: &Connection, names: &BTreeSet<String>) -> rusqlite::Result<Vec<String>> {
    let mut stmt = conn.prepare(
        "SELECT DISTINCT local_alias, imported_path FROM imports WHERE local_alias IS NOT NULL",
    )?;
    let rows = stmt.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
    let mut aliases = Vec::new();
    for row in rows {
        let (alias, imported) = row?;
        let file = names_in(&imported, is_windows_path(&imported))
            .next_back()
            .unwrap_or_default();
        let last = file.rsplit(['.', ':']).next().unwrap_or_default();
        if names.contains(last) {
            aliases.push(alias);
        }
    }
    Ok(aliases)
}

/// Reindex, then re-embed the reindexed symbols or record the embed debt;
/// the entry point of `update` and `sync`, which hold the build lock while
/// the embedding backend is contacted.
pub fn reindex_with_embeddings(
    conn: &mut Connection,
    workspace: &str,
    paths: &[String],
) -> ReindexResult {
    let mut result = reindex_paths(conn, workspace, paths);
    let owed = crate::embeddings::reembed_updated_symbols(
        conn,
        workspace,
        &result.reindexed_symbol_ids,
        &result.dropped_embedding_models,
    );
    settle_debt(conn, &mut result, owed);
    result
}

/// Reindex drifted paths and record the embed debt with no backend contact;
/// the read path's repair, which holds the build lock and must stay offline.
pub fn repair_drift(conn: &mut Connection, workspace: &str, drifted: &[String]) -> ReindexResult {
    let mut result = reindex_paths(conn, workspace, drifted);
    let owed = crate::embeddings::embed_debt(
        conn,
        &result.reindexed_symbol_ids,
        &result.dropped_embedding_models,
    );
    settle_debt(conn, &mut result, owed);
    result
}

/// Record `owed` as the pass's embed debt and carry it on the result.
fn settle_debt(conn: &Connection, result: &mut ReindexResult, owed: usize) {
    if owed > 0 {
        record_embed_debt(conn, owed);
    }
    result.symbols_awaiting_embed = owed;
}

/// Best-effort embed-debt event so doctor can report a fully dropped index.
pub fn record_embed_debt(conn: &Connection, count: usize) {
    let _ = conn.execute(
        "INSERT INTO events (ts, name, session_id, attrs) VALUES (?, 'embed_debt', '', ?)",
        params![crate::timefmt::now_iso(), count.to_string()],
    );
}

/// The latest recorded embed-debt count; 0 when none or unreadable.
pub fn recorded_embed_debt(conn: &Connection) -> usize {
    conn.query_row(
        "SELECT attrs FROM events WHERE name = 'embed_debt' ORDER BY id DESC LIMIT 1",
        [],
        |r| r.get::<_, String>(0),
    )
    .ok()
    .and_then(|s| s.trim().parse().ok())
    .unwrap_or(0)
}

const EMBEDDING_TABLES: [&str; 2] = ["embeddings", "embeddings_mv"];

/// Delete the embedding rows of the symbols that `symbols` selects for `param`; returns
/// (model, rowid) of the base rows.
fn delete_embeddings(
    conn: &Connection,
    symbols: &str,
    param: &str,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let rowids = conn
        .prepare_cached(&format!(
            "SELECT model, rowid FROM embeddings WHERE symbol_id IN ({symbols})"
        ))?
        .query_map([param], |r| Ok((r.get(0)?, r.get(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    for table in EMBEDDING_TABLES {
        conn.prepare_cached(&format!(
            "DELETE FROM {table} WHERE symbol_id IN ({symbols})"
        ))?
        .execute([param])?;
    }
    Ok(rowids)
}

/// What tells the symbols of an unchanged file apart, whatever their ids: names, kind and span.
type SymbolPlace = (String, Option<String>, String, [Option<i64>; 4]);

/// The symbols of a file with their ids, in the order they were stored.
fn symbol_places(conn: &Connection, file_id: &str) -> rusqlite::Result<Vec<(String, SymbolPlace)>> {
    let mut stmt = conn.prepare_cached(
        "SELECT id, name, qualified_name, kind, line_start, line_end, column_start, column_end
         FROM symbols WHERE file_id = ? ORDER BY rowid",
    )?;
    let rows = stmt.query_map([file_id], |r| {
        let span = [r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?];
        Ok((r.get(0)?, (r.get(1)?, r.get(2)?, r.get(3)?, span)))
    })?;
    rows.collect()
}

/// Give the embedding rows of the replaced symbols to their successors in the file; returns
/// (model, rowid) of the rows deleted because their symbol has none.
fn move_embeddings(
    conn: &Connection,
    replaced: Vec<(String, SymbolPlace)>,
    file_id: Option<&str>,
) -> rusqlite::Result<Vec<(String, i64)>> {
    let mut successors: HashMap<SymbolPlace, VecDeque<String>> = HashMap::new();
    if !replaced.is_empty()
        && let Some(file_id) = file_id
    {
        for (id, place) in symbol_places(conn, file_id)? {
            successors.entry(place).or_default().push_back(id);
        }
    }
    let mut deleted = Vec::new();
    for (old_id, place) in replaced {
        let Some(id) = successors.get_mut(&place).and_then(VecDeque::pop_front) else {
            deleted.extend(delete_embeddings(conn, "?", &old_id)?);
            continue;
        };
        // An update keeps the row id, by which the vec0 mirror finds the row.
        for table in EMBEDDING_TABLES {
            conn.prepare_cached(&format!(
                "UPDATE {table} SET symbol_id = ?1 WHERE symbol_id = ?2"
            ))?
            .execute([&id, &old_id])?;
        }
    }
    Ok(deleted)
}

/// Parse and insert one file inside the graft transaction; returns its new file id.
#[allow(clippy::too_many_arguments)]
fn run_graft_leg(
    tx: &Connection,
    ids: &mut IdGen,
    stored_repo: &str,
    rel_to_repo: &str,
    abs_path: &str,
    language: &str,
    repo_edges: &mut RepoEdges,
) -> Result<Option<String>, String> {
    let file_hash = scanner::file_sha256(Path::new(abs_path))?;
    let mut pf = parse_dispatch::parse_language_file(language, Path::new(abs_path))?;
    insert_parsed_file(
        tx,
        ids,
        stored_repo,
        rel_to_repo,
        abs_path,
        language,
        &file_hash,
        &mut pf,
        repo_edges,
    )?;
    let file_id: Option<String> = tx
        .query_row(
            "SELECT id FROM files WHERE repo_id = ? AND path = ?",
            params![stored_repo, rel_to_repo],
            |r| r.get(0),
        )
        .ok();
    Ok(file_id)
}

/// Roll the whole file leg back (caller dropped the tx) and record why; a
/// path is reported once however many ids the store files it under.
fn record_failure(
    conn: &Connection,
    ids: &mut IdGen,
    stored_repo: &str,
    rel_to_repo: &str,
    abs_path: &str,
    err: &str,
    result: &mut ReindexResult,
) {
    let _ = insert_parse_error(conn, ids, stored_repo, rel_to_repo, err, None);
    let reported = format!("{abs_path}: ");
    if !result.errors.iter().any(|e| e.starts_with(&reported)) {
        result.errors.push(format!("{reported}{err}"));
    }
}

/// Best-effort copy of a file's current size and mtime onto its stat row.
fn refresh_stat_row(conn: &Connection, file_id: &str, st: &std::fs::Metadata) {
    let _ = conn.execute(
        "UPDATE files SET size = ?, mtime = ? WHERE id = ?",
        params![st.len() as i64, mtime_f64(st).unwrap_or(0.0), file_id],
    );
}

/// The path's language-mapped suffix (`.py`, `.rs`, …) when it is a source file.
fn source_suffix(abs_path: &str) -> Option<String> {
    let suffix = Path::new(abs_path)
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| format!(".{e}"))?;
    scanner::extension_language(&suffix).map(|_| suffix)
}

/// Whether a parser reads the file.
fn is_parsed(abs_path: &str) -> bool {
    source_suffix(abs_path).is_some_and(|suffix| {
        let language = scanner::resolve_file_language(&suffix, Path::new(abs_path));
        cairn_parse::registry::is_language_available(&language)
    })
}

/// The tracked row for an absolute path: `(id, repo_id, path, hash)`, or None.
fn find_tracked_file_row(
    conn: &Connection,
    abs_path: &str,
    repo: &str,
    rel_to_repo: &str,
) -> Option<(String, String, String, Option<String>)> {
    let row = |path: &str, repo_id: &str| -> Option<(String, String, String, Option<String>)> {
        conn.query_row(
            "SELECT id, repo_id, path, hash FROM files WHERE path = ? AND repo_id = ?",
            params![path, repo_id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .ok()
    };
    row(rel_to_repo, repo).or_else(|| row(abs_path, repo))
}

/// Stored repositories nested under `repo` (ids of the shape `<repo>/…`),
/// each as `(repo id, path relative to it)`, for a path under one of them.
fn nested_placements(conn: &Connection, repo: &str, rel_to_repo: &str) -> Vec<(String, String)> {
    let prefix = format!("{repo}/");
    stored_repo_ids_all(conn)
        .into_iter()
        .filter_map(|id| {
            let nested = id.strip_prefix(&prefix)?;
            let rel = rel_to_repo.strip_prefix(&format!("{nested}/"))?;
            Some((id, rel.to_string()))
        })
        .collect()
}

/// Every repository id the files table is filed under.
fn stored_repo_ids_all(conn: &Connection) -> Vec<String> {
    let Ok(mut stmt) = conn.prepare("SELECT DISTINCT repo_id FROM files") else {
        return Vec::new();
    };
    stmt.query_map([], |r| r.get(0))
        .map(|rows| rows.flatten().collect())
        .unwrap_or_default()
}

/// Reindex the changed files of every discovered repository, or of `repo` only;
/// the entry the CLI update command drives.
pub fn incremental_update(
    workspace: &str,
    db_path: &str,
    repo: Option<&str>,
    diff_ref: Option<&str>,
) -> Result<UpdateSummary, String> {
    let repos: Vec<String> = match repo {
        Some(repo) => vec![repo.to_string()],
        None => scanner::discover_repo_records(workspace)?
            .into_iter()
            .map(|r| r.repo_id)
            .collect(),
    };
    incremental_update_repos(workspace, db_path, &repos, diff_ref)
}

/// Reindex the changed files of exactly `repos` under the store's build lock.
pub fn incremental_update_repos(
    workspace: &str,
    db_path: &str,
    repos: &[String],
    diff_ref: Option<&str>,
) -> Result<UpdateSummary, String> {
    let (_lock, mut conn) = cairn_store::swap::open_locked(Path::new(db_path))?;
    let mut all_paths: Vec<String> = Vec::new();
    let mut detect_errors: Vec<String> = Vec::new();
    for r in repos {
        let repo_path = scanner::resolve_repo_path(workspace, r)?;
        match changed_source_files(workspace, &repo_path, Some(&conn), diff_ref) {
            Ok(changed) => {
                for warning in &changed.warnings {
                    detect_errors.push(format!("detect/{r}: {warning}"));
                }
                all_paths.extend(
                    changed
                        .paths
                        .into_iter()
                        .map(|rel| repo_path.join(rel).to_string_lossy().into_owned()),
                );
            }
            Err(e) => detect_errors.push(format!("detect/{r}: {e}")),
        }
    }

    let result = reindex_with_embeddings(&mut conn, workspace, &all_paths);
    detect_errors.extend(result.errors);
    Ok(UpdateSummary {
        repos_scanned: repos.len(),
        files_reindexed: result.reindexed,
        files_deleted: result.deleted,
        errors: detect_errors,
        fatal: result.fatal,
        skipped_excluded: result.skipped_excluded,
        symbols_awaiting_embed: result.symbols_awaiting_embed,
        links: result.links,
    })
}

/// The `diff_ref` range's paths (Err on git failure), else worktree diff,
/// untracked files, and files-table stat drift.
pub(crate) fn changed_source_files(
    workspace: &str,
    repo_path: &Path,
    conn: Option<&Connection>,
    diff_ref: Option<&str>,
) -> Result<ChangedFiles, String> {
    if let Some(diff_ref) = diff_ref {
        let paths = git_paths(&["diff", "-z", "--name-only", diff_ref], repo_path)?;
        return Ok(with_warnings(filter_source_paths(paths), Vec::new()));
    }

    let mut paths: Vec<String> = Vec::new();
    let mut warnings: Vec<String> = Vec::new();
    // Each git leg degrades independently: a repo with no commits fails
    // `diff HEAD` but its untracked files still scan.
    match git_paths(&["diff", "-z", "--name-only", "HEAD"], repo_path) {
        Ok(diff) => paths.extend(diff),
        Err(e) => warnings.push(format!("git diff HEAD: {e}")),
    }
    match git_paths(
        &["ls-files", "-z", "--others", "--exclude-standard"],
        repo_path,
    ) {
        Ok(untracked) => paths.extend(untracked),
        Err(e) => warnings.push(format!("git ls-files --others: {e}")),
    }
    if let Some(conn) = conn {
        paths.extend(changed_via_stat(workspace, repo_path, conn));
    }
    let filtered = filter_source_paths(paths);
    warnings.retain(|w| !w.is_empty());
    Ok(with_warnings(filtered, warnings))
}

/// Paths plus detection warnings (empty when every leg ran clean).
#[derive(Debug, Clone, Default)]
pub struct ChangedFiles {
    pub paths: Vec<String>,
    pub warnings: Vec<String>,
}

fn with_warnings(paths: Vec<String>, warnings: Vec<String>) -> ChangedFiles {
    ChangedFiles { paths, warnings }
}

fn filter_source_paths(paths: Vec<String>) -> Vec<String> {
    let mut seen: HashSet<String> = HashSet::new();
    paths
        .into_iter()
        .filter(|path| {
            !path.is_empty() && source_suffix(path).is_some() && seen.insert(path.clone())
        })
        .collect()
}

/// A NUL-separated git path listing; Err carries git's stderr.
fn git_paths(args: &[&str], cwd: &Path) -> Result<Vec<String>, String> {
    let output = std::process::Command::new("git")
        .args(args)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("git {}: {e}", args.join(" ")))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        let detail = if stderr.is_empty() {
            format!("exit {}", output.status)
        } else {
            stderr
        };
        return Err(format!("git {}: {detail}", args.join(" ")));
    }
    Ok(output
        .stdout
        .split(|b| *b == 0)
        .filter(|p| !p.is_empty())
        .map(|p| String::from_utf8_lossy(p).into_owned())
        .collect())
}

/// Size-equal mtime drift only: content-unchanged when the hash matches; only
/// a repairing caller (`refresh_stat`) converges the stored stat row to disk.
fn unchanged_by_hash(
    conn: &Connection,
    file_id: &str,
    path: &Path,
    stored_hash: Option<&str>,
    st: &std::fs::Metadata,
    refresh_stat: bool,
) -> bool {
    let Some(stored) = stored_hash.filter(|h| !h.is_empty()) else {
        return false;
    };
    match scanner::file_sha256(path) {
        Ok(current) if current == stored => {
            if refresh_stat {
                refresh_stat_row(conn, file_id, st);
            }
            true
        }
        _ => false,
    }
}

/// One files-table stat row for drift detection.
struct FileStatRow {
    id: String,
    path: String,
    size: Option<i64>,
    mtime: Option<f64>,
    hash: Option<String>,
}

fn file_stat_rows(conn: &Connection, repo_id: &str) -> Option<Vec<FileStatRow>> {
    let mut stmt = conn
        .prepare("SELECT id, path, size, mtime, hash FROM files WHERE repo_id = ?")
        .ok()?;
    let rows = stmt
        .query_map([repo_id], |r| {
            Ok(FileStatRow {
                id: r.get(0)?,
                path: r.get(1)?,
                size: r.get(2)?,
                mtime: r.get(3)?,
                hash: r.get(4)?,
            })
        })
        .ok()?;
    Some(rows.collect::<Result<Vec<_>, _>>().unwrap_or_default())
}

/// The repo's indexable files; one walk serves every stored id of the repo.
fn walked_files(repo_name: &str, repo_path: &Path) -> Vec<scanner::FileInfo> {
    scanner::iter_files_walk(repo_name, repo_path)
        .map(|(files, _)| files)
        .unwrap_or_default()
}

/// Size/mtime comparison against the files table (the `cairn sync` signal).
fn changed_via_stat(workspace: &str, repo_path: &Path, conn: &Connection) -> Vec<String> {
    let scanned = scanner::repository_id_for_path(workspace, repo_path);
    let mut changed: Vec<String> = Vec::new();
    let mut walked: Option<Vec<scanner::FileInfo>> = None;
    for repo_name in crate::state::stored_repo_ids(conn, workspace, &scanned) {
        let Some(file_rows) = file_stat_rows(conn, &repo_name) else {
            continue;
        };

        let mut existing_rel: HashSet<String> = HashSet::new();
        for row in file_rows {
            existing_rel.insert(row.path.clone());
            let p = if Path::new(&row.path).is_absolute() {
                PathBuf::from(&row.path)
            } else {
                repo_path.join(&row.path)
            };
            let Ok(st) = std::fs::metadata(&p) else {
                changed.push(row.path); // deleted since last index
                continue;
            };
            let size_changed = st.len() as i64 != row.size.unwrap_or(0);
            let mtime_drifted =
                (mtime_f64(&st).unwrap_or(0.0) - row.mtime.unwrap_or(0.0)).abs() > 0.5;
            if size_changed
                || (mtime_drifted
                    && !unchanged_by_hash(conn, &row.id, &p, row.hash.as_deref(), &st, true))
            {
                changed.push(row.path);
            }
        }

        for f in walked.get_or_insert_with(|| walked_files(&repo_name, repo_path)) {
            if !existing_rel.contains(&f.rel_path) {
                changed.push(f.rel_path.clone());
            }
        }
    }
    changed
}

/// Freshness-probe debounce window: back-to-back reads within it skip the walk.
pub const PROBE_DEBOUNCE_SECS: f64 = 2.0;

/// True when the last probe stamp `<db>.probe` is fresher than the debounce
/// window AND newer than the store file — a replaced store never debounces.
pub fn probe_recent(db: &Path) -> bool {
    let stamp = probe_stamp_path(db);
    let Ok(meta) = std::fs::metadata(&stamp) else {
        return false;
    };
    let Ok(modified) = meta.modified() else {
        return false;
    };
    if let Ok(db_modified) = std::fs::metadata(db).and_then(|m| m.modified())
        && db_modified > modified
    {
        return false;
    }
    modified
        .elapsed()
        .map(|e| e.as_secs_f64() < PROBE_DEBOUNCE_SECS)
        .unwrap_or(true)
}

/// Best-effort refresh of the probe stamp; a failed write only disables debounce.
pub fn mark_probe(db: &Path) {
    let _ = std::fs::write(probe_stamp_path(db), b"");
}

fn probe_stamp_path(db: &Path) -> PathBuf {
    let mut raw = db.as_os_str().to_os_string();
    raw.push(".probe");
    PathBuf::from(raw)
}

/// Files-table-vs-disk drift across every repo (the freshness probe); a path
/// is reported once however many ids the store files it under.
pub fn detect_changed(conn: &Connection, workspace: &str) -> Vec<String> {
    detect_changed_with(conn, workspace, true).unwrap_or_default()
}

/// `detect_changed` that surfaces a failed workspace discovery (a malformed
/// `cairn.json`) instead of reporting no drift.
pub fn detect_changed_result(conn: &Connection, workspace: &str) -> Result<Vec<String>, String> {
    detect_changed_with(conn, workspace, true)
}

/// `detect_changed_result` for a caller that will not repair what it reports:
/// the store is only read.
pub fn probe_changed(conn: &Connection, workspace: &str) -> Result<Vec<String>, String> {
    detect_changed_with(conn, workspace, false)
}

fn detect_changed_with(
    conn: &Connection,
    workspace: &str,
    refresh_stats: bool,
) -> Result<Vec<String>, String> {
    let records = scanner::discover_repo_records(workspace)?;
    let mut changed: Vec<String> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    for record in &records {
        let mut walked: Option<Vec<scanner::FileInfo>> = None;
        for repo_name in crate::state::stored_repo_ids(conn, workspace, &record.repo_id) {
            // An unknown repo scope never falls back to every repo's rows.
            let Some(file_rows) = file_stat_rows(conn, &repo_name) else {
                continue;
            };

            for row in &file_rows {
                let p = record.path.join(&row.path);
                let Ok(st) = std::fs::metadata(&p) else {
                    report_once(&mut changed, &mut seen, p.to_string_lossy().into_owned()); // deleted/moved
                    continue;
                };
                let size_changed = st.len() as i64 != row.size.unwrap_or(0);
                let mtime_drifted =
                    (mtime_f64(&st).unwrap_or(0.0) - row.mtime.unwrap_or(0.0)).abs() > 0.5;
                if size_changed
                    || (mtime_drifted
                        && !unchanged_by_hash(
                            conn,
                            &row.id,
                            &p,
                            row.hash.as_deref(),
                            &st,
                            refresh_stats,
                        ))
                {
                    report_once(&mut changed, &mut seen, p.to_string_lossy().into_owned());
                }
            }

            // New source files not yet in the DB; compare on both stored forms.
            let existing: HashSet<&str> = file_rows.iter().map(|r| r.path.as_str()).collect();
            for f in walked.get_or_insert_with(|| walked_files(&repo_name, &record.path)) {
                if !existing.contains(f.rel_path.as_str()) && !existing.contains(f.path.as_str()) {
                    report_once(&mut changed, &mut seen, f.path.clone());
                }
            }
        }
    }

    // A nested repository discovery no longer lists is drift once its files
    // are gone from disk.
    let discovered: HashSet<&str> = records.iter().map(|r| r.repo_id.as_str()).collect();
    let stored_ids = stored_repo_ids_all(conn);
    for record in &records {
        let prefix = format!("{}/", record.repo_id);
        for repo_id in &stored_ids {
            if discovered.contains(repo_id.as_str()) || !repo_id.starts_with(&prefix) {
                continue;
            }
            let root = record
                .path
                .join(repo_id.strip_prefix(&prefix).unwrap_or(""));
            let Some(file_rows) = file_stat_rows(conn, repo_id) else {
                continue;
            };
            for row in file_rows {
                let p = if Path::new(&row.path).is_absolute() {
                    PathBuf::from(&row.path)
                } else {
                    root.join(&row.path)
                };
                if !p.exists() {
                    report_once(&mut changed, &mut seen, p.to_string_lossy().into_owned());
                }
            }
        }
    }

    // The rows of an unfinished file match the disk, but links into it are missing.
    let mut roots = RepoRoots::default();
    for file in unfinished_files(conn) {
        let path = roots.path_of(workspace, &file.repo, &file.path);
        if let Some(path) = path.filter(|path| !file.fails_again(path)) {
            report_once(&mut changed, &mut seen, path.to_string_lossy().into_owned());
        }
    }
    Ok(changed)
}

/// Add `path` to `changed` unless it is already listed.
fn report_once(changed: &mut Vec<String>, seen: &mut HashSet<String>, path: String) {
    if seen.insert(path.clone()) {
        changed.push(path);
    }
}

/// Reindex drifted paths and record the embed debt; a store-level fault (or,
/// in strict mode, a shortfall no per-file failure explains) is an error and
/// a per-file failure stays in the caller's drift.
pub fn repair_changed(
    conn: &mut Connection,
    workspace: &str,
    drifted: &[String],
    strict: bool,
) -> Result<usize, String> {
    let result = repair_drift(conn, workspace, drifted);
    if !result.fatal.is_empty() {
        return Err(format!("graph refresh failed: {}", result.fatal.join("; ")));
    }
    let repaired = result.reindexed + result.deleted;
    // A per-file failure leaves its path in the caller's drift; a refused one
    // needs no repair.
    let settled = repaired + result.skipped_excluded.len() + result.errors.len();
    if strict && settled != drifted.len() {
        return Err(format!(
            "graph refresh incomplete: {repaired}/{} file(s)",
            drifted.len()
        ));
    }
    Ok(repaired)
}
