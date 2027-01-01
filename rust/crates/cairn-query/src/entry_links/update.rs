//! Compute the links of all entries and bring the store in line with them.

use std::collections::BTreeMap;
use std::fs::FileType;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use cairn_store::schema::{link_state, open_existing, set_link_state};
use cairn_store::swap::store_id;
use rusqlite::types::ValueRef;
use rusqlite::{Connection, Transaction, TransactionBehavior, params};
use sha2::{Digest, Sha256};

use super::mentions::{Mention, mentions};
use super::read::plain;
use super::resolve::Resolver;
use super::{CodeLink, EntryLink};
use crate::tools_km::{Bundle, Concept, LinkReview, entry_kind, resolve_lenient};

/// Raised when the rules change, so that stored links are computed again.
const RULES_VERSION: u32 = 1;
const ENTRY_FOLDERS: &[&str] = &[
    "compass",
    "knowledge",
    "memory/archived",
    "memory/raw",
    "memory/tribal",
    "wiki/documents",
    "wiki/features",
];
const READERS: usize = 8;
const REPEATS: usize = 3;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    IfChanged,
    Always,
}

/// Why a name made no link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Obstacle {
    Symbols(usize),
    Files(usize),
    Entries(usize),
    NoSuchEntry,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unlinked {
    pub entry: String,
    pub name: String,
    pub why: Obstacle,
    /// The name stands in `relates_to`.
    pub declared: bool,
}

#[derive(Debug, Clone, Default)]
pub struct Computed {
    pub entries: usize,
    pub entry_links: Vec<EntryLink>,
    pub code_links: Vec<CodeLink>,
    pub unlinked: Vec<Unlinked>,
    /// Ids of the entry files, and folders ending in `/`, that could not be read, with the reason.
    pub unreadable: Vec<(String, String)>,
}

impl Computed {
    /// Name on stderr each entry file and folder that was left out.
    pub fn warn_unreadable(&self) {
        for (id, why) in &self.unreadable {
            let links = if id.ends_with('/') {
                "the links of its entries are"
            } else {
                "its links are"
            };
            eprintln!(
                "warning: could not read {}, {links} left out: {why}",
                plain(id)
            );
        }
    }
}

pub enum Built {
    Ready,
    NotBuilt,
    Failed(String),
}

/// All links of the entry files and the indexed code, without storing them.
pub fn compute(conn: &Connection, bundle: &Bundle, workspace: &Path) -> Result<Computed, String> {
    compute_from(conn, bundle, workspace, &listing(&bundle.root))
}

/// Store the links in a write transaction of its own; None when nothing had changed.
/// The caller holds the lock of the knowledge folder.
pub fn update(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    mode: Mode,
) -> Result<Option<Computed>, String> {
    let transaction = Transaction::new_unchecked(conn, TransactionBehavior::Immediate)
        .map_err(|e| e.to_string())?;
    let computed = refresh(&transaction, bundle, workspace, mode)?;
    transaction.commit().map_err(|e| e.to_string())?;
    if let Some(computed) = &computed {
        prune_review(bundle, &computed.entry_links);
    }
    Ok(computed)
}

/// [`update`] on the store at `db`, under the folder lock; a missing store is not created.
pub fn update_store(
    db: &Path,
    bundle: &Bundle,
    workspace: &Path,
    mode: Mode,
) -> Result<Option<Computed>, String> {
    if !db.exists() {
        return Ok(None);
    }
    // Locking creates a missing knowledge folder.
    let _lock = bundle
        .root
        .is_dir()
        .then(|| bundle.lock())
        .transpose()
        .map_err(|e| e.to_string())?;
    for _ in 0..=REPEATS {
        let before = store_id(db);
        let conn = open_existing(db).map_err(|e| format!("open store {}: {e}", db.display()))?;
        let updated = update(&conn, bundle, workspace, mode);
        // A full build may have replaced the file that was just written.
        if store_id(db) == before {
            return updated;
        }
    }
    Err(format!(
        "{} was replaced during every attempt",
        db.display()
    ))
}

/// Build the links of a store that has none yet.
pub fn ensure_built(db: &Path, bundle: &Bundle, workspace: &Path, may_write: bool) -> Built {
    if !db.exists() {
        return Built::NotBuilt;
    }
    match cairn_store::conn::open_read_only(db).and_then(|conn| link_state(&conn)) {
        Ok(Some(_)) => Built::Ready,
        Ok(None) if !may_write => Built::NotBuilt,
        Ok(None) => match update_store(db, bundle, workspace, Mode::IfChanged) {
            Ok(computed) => {
                if let Some(computed) = computed {
                    computed.warn_unreadable();
                }
                Built::Ready
            }
            Err(why) => Built::Failed(why),
        },
        Err(e) => Built::Failed(e.to_string()),
    }
}

fn refresh(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    mode: Mode,
) -> Result<Option<Computed>, String> {
    let failed = |e: rusqlite::Error| e.to_string();
    let listing = listing(&bundle.root);
    let inputs = inputs_hash(conn, workspace, &listing.files).map_err(failed)?;
    let prefix = format!("{RULES_VERSION}:{inputs}:");
    let state = |unreadable: usize| -> rusqlite::Result<String> {
        let links = links_hash(conn)?;
        Ok(format!("{prefix}{links}:{unreadable}"))
    };
    let stored = link_state(conn).map_err(failed)?;
    // The stored links are only hashed when the inputs are the same.
    let may_be_current =
        mode == Mode::IfChanged && stored.as_deref().is_some_and(|s| s.starts_with(&prefix));
    if may_be_current && stored == Some(state(0).map_err(failed)?) {
        return Ok(None);
    }
    let computed = compute_from(conn, bundle, workspace, &listing)?;
    store_entry_links(conn, &computed.entry_links).map_err(failed)?;
    store_code_links(conn, &computed.code_links).map_err(failed)?;
    let current = state(computed.unreadable.len()).map_err(failed)?;
    if stored.as_ref() != Some(&current) {
        set_link_state(conn, &current).map_err(failed)?;
    }
    Ok(Some(computed))
}

pub(super) struct EntryFile {
    pub(super) id: String,
    path: PathBuf,
    /// Size, modification time and inode, which change with the content.
    stamp: (u64, u128, u64),
    /// Why the file must not be read.
    refusal: Option<&'static str>,
}

impl EntryFile {
    pub(super) fn text(&self) -> Result<String, String> {
        match self.refusal {
            Some(why) => Err(why.to_string()),
            None => std::fs::read_to_string(&self.path).map_err(|e| e.to_string()),
        }
    }
}

/// Only a link or a file behind one costs a look at its target.
fn refusal(root: &Path, path: &Path, kind: FileType, behind_link: bool) -> Option<&'static str> {
    let linked = behind_link || kind.is_symlink();
    if linked && !resolve_lenient(path).starts_with(resolve_lenient(root)) {
        return Some("leads out of the knowledge folder");
    }
    let special = if kind.is_symlink() {
        std::fs::metadata(path).is_ok_and(|meta| !meta.is_file())
    } else {
        !kind.is_file()
    };
    special.then_some("not a regular file")
}

fn stamp(path: &Path) -> (u64, u128, u64) {
    let Ok(meta) = std::fs::metadata(path) else {
        return (0, 0, 0);
    };
    let modified = meta
        .modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map_or(0, |since| since.as_nanos());
    #[cfg(unix)]
    let inode = std::os::unix::fs::MetadataExt::ino(&meta);
    #[cfg(not(unix))]
    let inode = 0;
    (meta.len(), modified, inode)
}

struct Listing {
    files: Vec<EntryFile>,
    /// Folders that exist and could not be listed in full, each with the reason.
    unlisted: BTreeMap<String, String>,
}

/// The entry files, sorted by id. Folders without entries are not walked.
pub(super) fn entry_files(root: &Path) -> Vec<EntryFile> {
    listing(root).files
}

fn listing(root: &Path) -> Listing {
    let mut files = Vec::new();
    let mut unlisted = BTreeMap::new();
    let mut leave_out = |folder: &Path, e: std::io::Error| {
        let relative = folder.strip_prefix(root).unwrap_or(folder);
        let name = relative.to_string_lossy().replace('\\', "/");
        unlisted.insert(format!("{name}/"), e.to_string());
    };
    let mut folders: Vec<(PathBuf, bool)> = ENTRY_FOLDERS
        .iter()
        .map(|name| {
            let folder = root.join(name);
            let behind_link = folder
                .ancestors()
                .take_while(|dir| *dir != root)
                .any(Path::is_symlink);
            (folder, behind_link)
        })
        .collect();
    while let Some((folder, behind_link)) = folders.pop() {
        let found = match std::fs::read_dir(&folder) {
            Ok(found) => found,
            Err(e) => {
                if e.kind() != ErrorKind::NotFound {
                    leave_out(&folder, e);
                }
                continue;
            }
        };
        for entry in found {
            let (entry, kind) = match entry.and_then(|entry| Ok((entry.file_type()?, entry))) {
                Ok((kind, entry)) => (entry, kind),
                Err(e) => {
                    leave_out(&folder, e);
                    continue;
                }
            };
            let path = entry.path();
            // Looking at a child needs search permission; the listing already knows its kind.
            let is_folder = if kind.is_symlink() {
                std::fs::metadata(&path).map(|target| target.is_dir())
            } else {
                Ok(kind.is_dir())
            };
            if matches!(is_folder, Ok(true)) {
                folders.push((path, behind_link || kind.is_symlink()));
                continue;
            }
            let is_concept = path.extension().is_some_and(|e| e == "md")
                && path
                    .file_name()
                    .is_some_and(|name| name != "index.md" && name != "log.md");
            let Ok(relative) = path.strip_prefix(root) else {
                continue;
            };
            let id = relative
                .with_extension("")
                .to_string_lossy()
                .replace('\\', "/");
            if is_concept && entry_kind(&id).is_some() {
                let stamp = stamp(&path);
                let refusal = refusal(root, &path, kind, behind_link);
                files.push(EntryFile {
                    id,
                    path,
                    stamp,
                    refusal,
                });
            } else if let Err(e) = is_folder
                && e.kind() != ErrorKind::NotFound
            {
                leave_out(&path, e);
            }
        }
    }
    files.sort_by(|a, b| a.id.cmp(&b.id));
    Listing { files, unlisted }
}

type Read = Result<((String, Concept), Vec<Mention>), (String, String)>;

fn read(file: &EntryFile) -> Read {
    match file.text() {
        Ok(text) => {
            let concept = Concept::from_text(&text, file.id.clone());
            let mentioned = mentions(&file.id, &concept);
            Ok(((file.id.clone(), concept), mentioned))
        }
        Err(why) => Err((file.id.clone(), why)),
    }
}

/// The files and what each names, read on a few threads, in the order given.
fn read_all(files: &[EntryFile]) -> Vec<Read> {
    let share = files.len().div_ceil(READERS).max(1);
    std::thread::scope(|scope| {
        let readers: Vec<_> = files
            .chunks(share)
            .map(|chunk| scope.spawn(move || chunk.iter().map(read).collect::<Vec<_>>()))
            .collect();
        readers
            .into_iter()
            .flat_map(|reader| {
                reader
                    .join()
                    .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
            })
            .collect()
    })
}

fn compute_from(
    conn: &Connection,
    bundle: &Bundle,
    workspace: &Path,
    listing: &Listing,
) -> Result<Computed, String> {
    let mut computed = Computed {
        unreadable: listing.unlisted.clone().into_iter().collect(),
        ..Computed::default()
    };
    let mut entries = Vec::new();
    let mut names = Vec::new();
    for read in read_all(&listing.files) {
        match read {
            Ok((entry, mentioned)) => {
                entries.push(entry);
                names.push(mentioned);
            }
            Err(unreadable) => computed.unreadable.push(unreadable),
        }
    }
    computed.entries = entries.len();
    let mut resolver =
        Resolver::new(conn, bundle, workspace, &entries).map_err(|e| e.to_string())?;
    for ((id, concept), mentioned) in entries.iter().zip(names) {
        resolver
            .add_links(id, concept, mentioned, &mut computed)
            .map_err(|e| e.to_string())?;
    }
    Ok(computed)
}

fn hash_rows(hasher: &mut Sha256, conn: &Connection, sql: &str) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(sql)?;
    let columns = statement.column_count();
    let mut rows = statement.query([])?;
    while let Some(row) = rows.next()? {
        for column in 0..columns {
            hash_value(hasher, row.get_ref(column)?);
        }
    }
    hasher.update([1]);
    Ok(())
}

/// Tagged and length-prefixed, so that no two rows feed the same bytes.
fn hash_value(hasher: &mut Sha256, value: ValueRef) {
    let number;
    let (tag, bytes): (u8, &[u8]) = match value {
        ValueRef::Null => (0, &[]),
        ValueRef::Integer(integer) => {
            number = integer.to_le_bytes();
            (1, &number)
        }
        ValueRef::Real(real) => {
            number = real.to_le_bytes();
            (2, &number)
        }
        ValueRef::Text(text) => (3, text),
        ValueRef::Blob(blob) => (4, blob),
    };
    hasher.update([tag]);
    hasher.update((bytes.len() as u64).to_le_bytes());
    hasher.update(bytes);
}

/// Over everything the links are computed from.
fn inputs_hash(
    conn: &Connection,
    workspace: &Path,
    files: &[EntryFile],
) -> rusqlite::Result<String> {
    let mut hasher = Sha256::new();
    hasher.update(format!("{workspace:?}\0"));
    for file in files {
        hasher.update(format!("{:?}{:?}\0", file.id, file.stamp));
    }
    for sql in [
        "SELECT repo_id, path, hash FROM files ORDER BY repo_id, path",
        "SELECT id, path FROM repos ORDER BY id",
        "SELECT COUNT(*) FROM symbols",
    ] {
        hash_rows(&mut hasher, conn, sql)?;
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Over the stored links, so that rows written by anything else are noticed.
fn links_hash(conn: &Connection) -> rusqlite::Result<String> {
    let mut hasher = Sha256::new();
    for sql in [
        "SELECT doc_id, related_id, relation, kind, provenance FROM knowledge_edges \
         ORDER BY doc_id, related_id, relation, kind",
        "SELECT doc_id, target_kind, path, name, line, origin FROM knowledge_code_links \
         ORDER BY doc_id, target_kind, path, name",
    ] {
        hash_rows(&mut hasher, conn, sql)?;
    }
    Ok(format!("{:x}", hasher.finalize()))
}

/// Write only the differences, so that a link that stays keeps its creation time.
fn store_entry_links(conn: &Connection, links: &[EntryLink]) -> rusqlite::Result<()> {
    let mut statement =
        conn.prepare("SELECT doc_id, related_id, relation, kind, provenance FROM knowledge_edges")?;
    let mut stored = statement
        .query_map([], |row| {
            let key: [String; 4] = [row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?];
            Ok((key, row.get::<_, Option<String>>(4)?))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0.0, |since| since.as_secs_f64());
    for link in links {
        let key = [&link.doc_id, &link.related_id, &link.relation, &link.kind].map(String::clone);
        match stored.remove(&key) {
            Some(origin) if origin.as_ref() == Some(&link.origin) => {}
            Some(_) => {
                conn.prepare_cached(
                    "UPDATE knowledge_edges SET provenance = ?5 \
                     WHERE doc_id = ?1 AND related_id = ?2 AND relation = ?3 AND kind = ?4",
                )?
                .execute(params![
                    link.doc_id,
                    link.related_id,
                    link.relation,
                    link.kind,
                    link.origin
                ])?;
            }
            None => {
                conn.prepare_cached(
                    "INSERT INTO knowledge_edges \
                     (doc_id, related_id, relation, kind, provenance, created_at) \
                     VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
                )?
                .execute(params![
                    link.doc_id,
                    link.related_id,
                    link.relation,
                    link.kind,
                    link.origin,
                    now
                ])?;
            }
        }
    }
    for key in stored.into_keys() {
        conn.prepare_cached(
            "DELETE FROM knowledge_edges \
             WHERE doc_id = ?1 AND related_id = ?2 AND relation = ?3 AND kind = ?4",
        )?
        .execute(rusqlite::params_from_iter(key))?;
    }
    Ok(())
}

fn store_code_links(conn: &Connection, links: &[CodeLink]) -> rusqlite::Result<()> {
    let mut statement = conn.prepare(
        "SELECT doc_id, target_kind, path, name, line, origin FROM knowledge_code_links",
    )?;
    let mut stored = statement
        .query_map([], |row| {
            let key: [String; 4] = [row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?];
            Ok((
                key,
                (row.get::<_, Option<i64>>(4)?, row.get::<_, String>(5)?),
            ))
        })?
        .collect::<rusqlite::Result<BTreeMap<_, _>>>()?;
    for link in links {
        let key = [&link.doc_id, &link.target_kind, &link.path, &link.name].map(String::clone);
        let unchanged = stored
            .remove(&key)
            .is_some_and(|(line, origin)| line == link.line && origin == link.origin);
        if !unchanged {
            conn.prepare_cached(
                "INSERT OR REPLACE INTO knowledge_code_links \
                 (doc_id, target_kind, path, name, line, origin) VALUES (?1, ?2, ?3, ?4, ?5, ?6)",
            )?
            .execute(params![
                link.doc_id,
                link.target_kind,
                link.path,
                link.name,
                link.line,
                link.origin
            ])?;
        }
    }
    for key in stored.into_keys() {
        conn.prepare_cached(
            "DELETE FROM knowledge_code_links \
             WHERE doc_id = ?1 AND target_kind = ?2 AND path = ?3 AND name = ?4",
        )?
        .execute(rusqlite::params_from_iter(key))?;
    }
    Ok(())
}

/// Drop the suggestions that the new links settle; a list that fails leaves the links stored.
fn prune_review(bundle: &Bundle, links: &[EntryLink]) {
    let pruned = LinkReview::load(bundle).and_then(|mut review| {
        review.prune(bundle, &|a, b| {
            links
                .iter()
                .any(|link| link.doc_id == a && link.related_id == b)
        });
        review.save(bundle)
    });
    if let Err(e) = pruned {
        eprintln!("warning: {e}");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCHEMA_ROWS: &str = "\
        INSERT INTO repos (id, name, path) VALUES ('', 'w', '.'), ('shop', 'shop', '.');
        INSERT INTO files (id, repo_id, path, language, hash) VALUES
            ('p1', '', 'src/pay.py', 'python', 'h'), ('p2', 'shop', 'src/pay.py', 'python', 'h'),
            ('u1', '', 'src/a/util.py', 'python', 'h'), ('u2', '', 'lib/util.py', 'python', 'h');
        INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start) VALUES
            ('1', 'p1', 'refund', 'refund', 'function', 1),
            ('2', 'p2', 'refund', 'refund', 'function', 1),
            ('3', 'p1', 'cancel', 'OrderBook.cancel', 'method', 5),
            ('4', 'p1', 'cancel', 'MyOrderBook.cancel', 'method', 9),
            ('5', 'u1', 'helper', 'helper', 'function', 2),
            ('6', 'u2', 'helper', 'helper', 'function', 2);
        INSERT INTO files (id, repo_id, path, language, hash) VALUES
            ('w1', '', 'web/Panel.ts', 'typescript', 'h'),
            ('w2', 'shop', 'web/Panel.ts', 'typescript', 'h'),
            ('m', '', 'src/ledger.rs', 'rust', 'h'), ('r', '', 'src/Runner.py', 'python', 'h'),
            ('c', '', 'src/Clock.py', 'python', 'h'), ('t', '', 'src/time.py', 'python', 'h');
        INSERT INTO symbols (id, file_id, name, qualified_name, kind, line_start, line_end,
            column_start, column_end) VALUES
            ('7', 'w1', 'Panel', 'web.Panel', 'class', 3, 9, 2, 3),
            ('8', 'w1', 'Panel', 'web.Panel', 'module', 1, 1, 0, 0),
            ('9', 'w2', 'Panel', 'web.Panel', 'class', 3, 9, 2, 3),
            ('10', 'w2', 'Panel', 'web.Panel', 'module', 1, 1, 0, 0),
            ('11', 'm', 'ledger', 'ledger', 'module', 4, 9, 0, 1),
            ('12', 'm', 'ledger', 'src.ledger', 'module', 1, 1, 0, 0),
            ('13', 'r', 'Runner', 'src.Runner', 'module', 1, 1, 0, 0),
            ('14', 'c', 'Clock', 'src.Clock', 'module', 1, 1, 0, 0),
            ('15', 't', 'Clock', 'Clock', 'class', 2, 5, 0, 8);";

    struct Workspace {
        dir: tempfile::TempDir,
        bundle: Bundle,
        db: PathBuf,
    }

    impl Workspace {
        fn new() -> Self {
            let dir = tempfile::tempdir().expect("tempdir");
            let db = dir.path().join("store.kg");
            let conn = cairn_store::schema::open_initialized(&db).expect("store");
            conn.execute_batch(SCHEMA_ROWS).expect("rows");
            let bundle = Bundle::new(dir.path().join(".knowledge"));
            Self { dir, bundle, db }
        }

        fn write(&self, id: &str, frontmatter: &str, body: &str) {
            let path = self.bundle.root.join(format!("{id}.md"));
            std::fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            let text = format!("---\ntype: T\n{frontmatter}---\n\n{body}\n");
            std::fs::write(path, text).expect("write");
        }

        fn update(&self, mode: Mode) -> Option<Computed> {
            update_store(&self.db, &self.bundle, self.dir.path(), mode).expect("update")
        }

        fn rows(&self, sql: &str) -> Vec<String> {
            let conn = cairn_store::schema::open_existing(&self.db).expect("store");
            let mut statement = conn.prepare(sql).expect("prepare");
            let rows = statement.query_map([], |row| row.get(0)).expect("query");
            rows.collect::<rusqlite::Result<_>>().expect("rows")
        }

        fn links(&self) -> Vec<String> {
            self.rows(
                "SELECT doc_id || ' > ' || related_id || ' ' || provenance FROM knowledge_edges
                 UNION ALL
                 SELECT doc_id || ' > ' || target_kind || ' ' || path || ' ' || name || ' ' || origin
                 FROM knowledge_code_links ORDER BY 1",
            )
        }
    }

    #[test]
    fn names_resolve_to_one_target_or_are_reported() {
        let workspace = Workspace::new();
        workspace.write(
            "knowledge/spec/a",
            "relates_to: [docs/b.md, compass/x, knowledge/spec/none]\n",
            "`refund()` `OrderBook::cancel` `helper()` `util.py` `a/util.py` `src/a/` \
             [gone](gone.md) `Refund`",
        );
        workspace.write(
            "wiki/documents/b",
            &format!("doc_source: {}/docs/b.md\n", workspace.dir.path().display()),
            "[code](../src/pay.py#L1) [itself](b.md) [folder](../lib)",
        );
        workspace.write(
            "memory/tribal/c",
            "steps:\n- {symbol: helper, file: util.py}\n- {symbol: helper, file: lib/util.py}\n",
            "`helper()`",
        );
        workspace.write("memory/drafts/d", "", "`refund()`");
        workspace.write(
            "knowledge/spec/e",
            "",
            "`Panel` `web.Panel` `ledger()` `Runner` `Clock`",
        );

        let computed = workspace.update(Mode::IfChanged).expect("computed");

        assert_eq!(
            workspace.links(),
            [
                "knowledge/spec/a > file src/a/util.py  path",
                "knowledge/spec/a > folder src/a  path",
                "knowledge/spec/a > symbol src/pay.py OrderBook.cancel code name",
                "knowledge/spec/a > symbol src/pay.py refund code name",
                "knowledge/spec/a > wiki/documents/b declared",
                "knowledge/spec/e > symbol src/Runner.py src.Runner code name",
                "knowledge/spec/e > symbol src/ledger.rs ledger code name",
                "knowledge/spec/e > symbol web/Panel.ts web.Panel code name",
                "memory/tribal/c > symbol lib/util.py helper step",
                "wiki/documents/b > file src/pay.py  markdown link",
                "wiki/documents/b > folder lib  markdown link",
            ]
        );
        let unlinked: Vec<(&str, &str, Obstacle)> = computed
            .unlinked
            .iter()
            .map(|u| (u.entry.as_str(), u.name.as_str(), u.why))
            .collect();
        assert_eq!(
            unlinked,
            [
                (
                    "knowledge/spec/a",
                    "knowledge/spec/none",
                    Obstacle::NoSuchEntry
                ),
                ("knowledge/spec/a", "gone.md", Obstacle::NoSuchEntry),
                ("knowledge/spec/a", "helper", Obstacle::Symbols(2)),
                ("knowledge/spec/e", "Clock", Obstacle::Symbols(2)),
                ("memory/tribal/c", "helper", Obstacle::Symbols(2)),
            ]
        );
    }

    #[test]
    fn an_update_writes_differences_and_notices_every_change() {
        let workspace = Workspace::new();
        workspace.write("knowledge/spec/a", "", "knowledge/spec/b `refund()`");
        workspace.write("knowledge/spec/b", "", "");
        workspace.update(Mode::IfChanged).expect("first");
        assert!(workspace.update(Mode::IfChanged).is_none());

        let conn = cairn_store::schema::open_existing(&workspace.db).expect("store");
        conn.execute_batch(
            "UPDATE knowledge_edges SET created_at = 7;
             INSERT INTO knowledge_edges VALUES
                 ('knowledge/spec/b', 'knowledge/spec/a', 'relates-to', 'derived', 'tag-overlap', 7);",
        )
        .expect("older rows");
        workspace.update(Mode::IfChanged).expect("foreign rows");
        assert_eq!(
            workspace.rows("SELECT kind || ' ' || created_at FROM knowledge_edges"),
            ["extracted 7.0"]
        );

        workspace.write("knowledge/spec/a", "", "only `refund()` now");
        workspace.update(Mode::IfChanged).expect("edited entry");
        assert_eq!(
            workspace.links(),
            ["knowledge/spec/a > symbol src/pay.py refund code name"]
        );

        conn.execute_batch(
            "UPDATE files SET hash = 'i'; DELETE FROM symbols WHERE name = 'refund';",
        )
        .expect("reindex");
        workspace.update(Mode::IfChanged).expect("changed code");
        assert_eq!(workspace.links(), Vec::<String>::new());
    }
}
