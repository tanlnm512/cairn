//! Edges-only SCIP index overlay: position-joined exact call/reference edges over the tree-sitter graph.

use std::collections::{HashMap, HashSet};

use prost::Message as _;
use rusqlite::Connection;

use super::proto;
use crate::scanner;
use crate::timefmt::now_iso;

/// scip.SymbolRole.Definition (bit 0x1); definition occurrences never emit edges.
const ROLE_DEFINITION: i32 = 0x1;

const SKIP_PARSE_ERROR: &str = "scip_parse_error";
const SKIP_JOIN_ANOMALY: &str = "scip_join_anomaly";
const SKIP_INDEX_TOO_LARGE: &str = "scip_index_too_large";
/// Reading an index larger than this would size the whole file into memory
/// up front (fs::read preallocates from metadata length) and OOM the build.
const MAX_INDEX_BYTES: u64 = 256 * 1024 * 1024;
/// Chunk size for `WHERE repo_id IN (...)` when preloading admissible files.
const REPO_ID_CHUNK: usize = 500;

/// Per-document edge-yield rate (kept / (kept + unjoined)) below which the
/// file keeps its tree-sitter edges and the anomaly is recorded.
const JOIN_ANOMALY_THRESHOLD: f64 = 0.5;

const SYMBOL_SPANS_SQL: &str = "
    SELECT id, kind, line_start, line_end
    FROM symbols
    WHERE file_id = ? AND line_start IS NOT NULL AND line_end IS NOT NULL
    ORDER BY (line_end - line_start) ASC, line_start DESC,
             column_start DESC, column_end ASC
";

const INSERT_EDGE: &str = "INSERT INTO edges (id, source_id, target_id, target_name, kind, line, \
     column, resolution, source) VALUES (?, ?, ?, ?, ?, ?, ?, ?, 'scip')";

/// Per-file authority: the covered file's tree-sitter call/reference edges give
/// way to the index's; other kinds and other files stay untouched.
const DELETE_FILE_CALLREF_EDGES: &str = "DELETE FROM edges WHERE kind IN ('calls','references') AND source_id IN \
     (SELECT id FROM symbols WHERE file_id = ?)";

const INSERT_SKIP: &str = "INSERT INTO skipped_files (id, repo_id, path, reason, recorded_at) \
     VALUES (?, ?, ?, ?, ?)";

/// Re-imports replace the earlier skip row for the same (repo, path, reason).
const DELETE_PRIOR_SKIP: &str =
    "DELETE FROM skipped_files WHERE repo_id = ? AND path = ? AND reason = ?";

/// Tree-sitter call/reference sites of one file, for (kind, line) disagreement
/// matching before the authority DELETE; scip rows never count as the incumbent.
const TS_SITES_SQL: &str = "SELECT e.kind, e.line, e.target_id, e.resolution \
     FROM edges e JOIN symbols s ON e.source_id = s.id \
     WHERE s.file_id = ? AND e.kind IN ('calls','references') \
     AND coalesce(e.source, '') != 'scip'";

/// One SCIP import record; field names mirror the import-row keys.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize)]
pub struct ImportRecord {
    pub index: String,
    pub documents: usize,
    pub matched_documents: usize,
    pub skipped_documents: usize,
    pub edges: usize,
    pub calls: usize,
    pub references: usize,
    pub exact: usize,
    pub unresolved: usize,
    pub joined_occurrences: usize,
    pub unjoined_occurrences: usize,
    pub join_anomalies: usize,
    pub disagreements: usize,
    pub upgrades: usize,
    /// Reference edges whose symbol is one of the index's `external_symbols`:
    /// a known dependency symbol (library, stdlib) with no workspace
    /// definition. Unresolvable by design, not a parser or join failure.
    pub external: usize,
    /// Documents skipped because the indexed file changed after the index was
    /// generated (file mtime > index mtime); they keep tree-sitter edges.
    pub stale_documents: usize,
}

/// (symbol id, 1-based line span) rows from `SYMBOL_SPANS_SQL`, innermost first.
type SpanRow = (String, i64, i64);

/// Declared symbol spans plus optional module fallback and file line count.
struct FileSpans {
    spans: Vec<SpanRow>,
    module_id: Option<String>,
    line_count: Option<i64>,
}

/// One preloaded admissible row from the `files` table.
struct FileRecord {
    id: String,
    repo_id: String,
    line_count: Option<i64>,
    mtime: Option<f64>,
}

/// (start_line, end_line, start_char, end_char), 0-based inclusive lines.
type Span = [i64; 4];

/// One planned edge row for `INSERT_EDGE`.
struct EdgeRow {
    id: String,
    source_id: String,
    target_id: Option<String>,
    target_name: String,
    kind: &'static str,
    line: i64,
    column: i64,
    resolution: &'static str,
}

/// Triage from `resolve_target`: exact join, unresolved target, or dropped occurrence.
enum TargetResolution {
    Exact(String),
    Unresolved,
    Dropped,
}

/// uuid4().hex counterpart: 32 lowercase hex chars, unique per row.
fn new_id() -> String {
    uuid::Uuid::new_v4().simple().to_string()
}

/// Best-effort readable name from a SCIP symbol string (a label, never a join key).
fn terminal_name(symbol: &str) -> String {
    let tail = symbol.rsplit(' ').next().unwrap_or("");
    let tail = tail.trim_end_matches(['(', ')', '.']);
    let tail = tail.rsplit('/').next().unwrap_or("");
    let tail = tail.rsplit('.').next().unwrap_or("");
    if tail.is_empty() {
        symbol.to_string()
    } else {
        tail.to_string()
    }
}

/// (start_line, end_line, start_char, end_char), 0-based inclusive lines; None without a range.
// `range` is the deprecated fallback encoding the contract still carries.
#[allow(deprecated)]
fn occurrence_span(occ: &proto::Occurrence) -> Option<Span> {
    match &occ.typed_range {
        Some(proto::occurrence::TypedRange::SingleLineRange(r)) => Some([
            i64::from(r.line),
            i64::from(r.line),
            i64::from(r.start_character),
            i64::from(r.end_character),
        ]),
        Some(proto::occurrence::TypedRange::MultiLineRange(r)) => Some([
            i64::from(r.start_line),
            i64::from(r.end_line),
            i64::from(r.start_character),
            i64::from(r.end_character),
        ]),
        // Deprecated repeated [startLine, startChar, (endLine,) endChar].
        None => match occ.range.as_slice() {
            [a, b, c] => Some([i64::from(*a), i64::from(*a), i64::from(*b), i64::from(*c)]),
            [a, b, c, d] => Some([i64::from(*a), i64::from(*c), i64::from(*b), i64::from(*d)]),
            _ => None,
        },
    }
}

/// Id of the first (innermost) symbol row whose 1-based line span contains the 0-based span.
fn innermost(spans: &[SpanRow], span: &Span) -> Option<String> {
    let (start_line, end_line) = (span[0], span[1]);
    spans
        .iter()
        .find(|(_, line_start, line_end)| {
            *line_start <= start_line + 1 && start_line < end_line + 1 && end_line < *line_end
        })
        .map(|(id, _, _)| id.clone())
}

/// True when `span` lies within the file's 0-based line bounds.
fn span_in_file(span: &Span, line_count: Option<i64>) -> bool {
    let (start_line, end_line) = (span[0], span[1]);
    start_line >= 0 && start_line <= end_line && line_count.is_none_or(|lc| lc > 0 && end_line < lc)
}

/// Owner of a position: the innermost declared symbol containing it, else the
/// file's module symbol when the position lies within the file; None outside.
fn containing_symbol(file_spans: &FileSpans, span: &Span) -> Option<String> {
    innermost(&file_spans.spans, span).or_else(|| {
        file_spans
            .module_id
            .clone()
            .filter(|_| span_in_file(span, file_spans.line_count))
    })
}

/// True when a SCIP symbol kind represents a callable entity.
fn is_callable_kind(kind: i32) -> bool {
    use proto::symbol_information::Kind;
    matches!(
        Kind::try_from(kind),
        Ok(Kind::Constructor
            | Kind::Function
            | Kind::Macro
            | Kind::Method
            | Kind::Operator
            | Kind::AbstractMethod
            | Kind::MethodSpecification
            | Kind::ProtocolMethod
            | Kind::PureVirtualMethod
            | Kind::TraitMethod
            | Kind::TypeClassMethod
            | Kind::MethodAlias
            | Kind::SingletonMethod
            | Kind::StaticMethod
            | Kind::Delegate
            | Kind::Extension
            | Kind::Getter
            | Kind::Setter
            | Kind::Subscript)
    )
}

/// True when a non-local SCIP symbol ends with its final descriptor written as
/// a method `name(<disambiguator>).` or a macro `name!`; a parameter `(name)`
/// or any type, term, namespace or meta descriptor is not a call.
fn has_callable_descriptor(symbol: &str) -> bool {
    if symbol.is_empty() || symbol.starts_with("local ") {
        return false;
    }
    let is_name_byte = |b: u8| !matches!(b, b' ' | b'/' | b'#' | b'.' | b':' | b'(' | b')');
    if let Some(stem) = symbol.strip_suffix('!') {
        return stem.bytes().last().is_some_and(is_name_byte);
    }
    let Some(before_close) = symbol.strip_suffix(").") else {
        return false;
    };
    before_close.rfind('(').is_some_and(|open| {
        before_close[..open]
            .bytes()
            .last()
            .is_some_and(is_name_byte)
    })
}

/// Classify a reference occurrence as `calls` or `references`.
fn edge_kind(occ: &proto::Occurrence, symbol_kinds: &HashMap<String, i32>) -> &'static str {
    if let Some(kind) = symbol_kinds.get(&occ.symbol).copied() {
        return if is_callable_kind(kind) {
            "calls"
        } else {
            "references"
        };
    }
    let callable_syntax = matches!(
        proto::SyntaxKind::try_from(occ.syntax_kind),
        Ok(proto::SyntaxKind::IdentifierFunction | proto::SyntaxKind::IdentifierMacro)
    );
    if callable_syntax || has_callable_descriptor(&occ.symbol) {
        "calls"
    } else {
        "references"
    }
}

/// Canonical /-separated form of a document's repo-relative path.
fn norm_rel(rel_path: &str) -> String {
    rel_path.replace('\\', "/")
}

/// The ids the store files each discovered repository under, scanned id first.
fn workspace_repo_ids(conn: &Connection, workspace: &str) -> Result<Vec<Vec<String>>, String> {
    scanner::discover_repo_records(workspace)?
        .into_iter()
        .map(|record| {
            Ok(crate::state::stored_repo_ids(
                conn,
                workspace,
                &record.repo_id,
            ))
        })
        .collect()
}

/// Preload the `files` rows of the admissible repo ids whose path is a document
/// path, keyed by path; one `files` scan per chunk of repo ids.
fn load_admissible_files(
    conn: &Connection,
    repo_ids: &[Vec<String>],
    document_paths: &HashSet<String>,
) -> Result<HashMap<String, Vec<FileRecord>>, String> {
    let mut unique_ids: Vec<&str> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for group in repo_ids {
        for id in group {
            if seen.insert(id.as_str()) {
                unique_ids.push(id.as_str());
            }
        }
    }
    let mut by_path: HashMap<String, Vec<FileRecord>> = HashMap::new();
    for chunk in unique_ids.chunks(REPO_ID_CHUNK) {
        let placeholders = vec!["?"; chunk.len()].join(",");
        let sql = format!(
            "SELECT id, repo_id, path, line_count, mtime FROM files WHERE repo_id IN ({placeholders})"
        );
        let mut stmt = conn.prepare(&sql).map_err(|e| e.to_string())?;
        let mapped = stmt
            .query_map(rusqlite::params_from_iter(chunk.iter().copied()), |row| {
                Ok((
                    row.get::<_, String>(2)?,
                    FileRecord {
                        id: row.get::<_, String>(0)?,
                        repo_id: row.get::<_, String>(1)?,
                        line_count: row.get::<_, Option<i64>>(3)?,
                        mtime: row.get::<_, Option<f64>>(4)?,
                    },
                ))
            })
            .map_err(|e| e.to_string())?;
        for row in mapped {
            let (path, rec) = row.map_err(|e| e.to_string())?;
            if document_paths.contains(&path) {
                by_path.entry(path).or_default().push(rec);
            }
        }
    }
    Ok(by_path)
}

/// Match `rel_path` to exactly one workspace repo; None when unmatched or ambiguous.
fn match_document_path<'a>(
    files_by_path: &'a HashMap<String, Vec<FileRecord>>,
    rel_path: &str,
    repo_ids: &[Vec<String>],
) -> Option<&'a FileRecord> {
    let matches = files_by_path.get(rel_path)?;
    let repos: Vec<usize> = repo_ids
        .iter()
        .enumerate()
        .filter(|(_, ids)| matches.iter().any(|rec| ids.contains(&rec.repo_id)))
        .map(|(index, _)| index)
        .collect();
    match repos.as_slice() {
        [only] => repo_ids[*only]
            .iter()
            .find_map(|id| matches.iter().find(|rec| &rec.repo_id == id)),
        _ => None,
    }
}

/// Read an index file; the error names the path.
fn read_index(scip_path: &str) -> Result<Vec<u8>, String> {
    std::fs::read(scip_path).map_err(|e| format!("cannot read SCIP index {scip_path}: {e}"))
}

/// Replace the (repo, path, reason) skip row for an index the overlay could
/// not apply; index-scoped rows (parse errors) carry an empty repo id.
pub(crate) fn replace_skip_row(
    conn: &Connection,
    repo_id: &str,
    path: &str,
    reason: &str,
) -> Result<(), String> {
    conn.execute(DELETE_PRIOR_SKIP, rusqlite::params![repo_id, path, reason])
        .map_err(|e| e.to_string())?;
    conn.execute(
        INSERT_SKIP,
        rusqlite::params![new_id(), repo_id, path, reason, now_iso()],
    )
    .map_err(|e| e.to_string())?;
    Ok(())
}

/// Record `scip_parse_error` for an index that fails to decode, replacing any earlier row.
fn record_parse_error(conn: &Connection, scip_path: &str) -> Result<(), String> {
    replace_skip_row(conn, "", scip_path, SKIP_PARSE_ERROR)
}

/// Return exact position-joined resolution, dropping counted join misses.
fn resolve_target(
    spans_by_rel: &HashMap<String, Option<FileSpans>>,
    def_sites: &HashMap<String, Vec<(String, Option<Span>)>>,
    symbol: &str,
    doc_rel: &str,
) -> TargetResolution {
    let sites = def_sites.get(symbol).map(Vec::as_slice).unwrap_or(&[]);
    let several_documents = sites
        .iter()
        .any(|(rel, _)| norm_rel(rel) != norm_rel(&sites[0].0));
    let defined_here = sites.iter().any(|(rel, _)| norm_rel(rel) == doc_rel);
    // rust-analyzer reuses one symbol for distinct items across test crates; other
    // indexers define one item in several documents (partial classes, reopened classes).
    let own_document_only = symbol.starts_with("local ")
        || (several_documents && (defined_here || symbol.starts_with("rust-analyzer ")));
    let filtered: Vec<(String, Option<Span>)>;
    let candidates = if own_document_only {
        filtered = sites
            .iter()
            .filter(|(rel, _)| norm_rel(rel) == doc_rel)
            .cloned()
            .collect();
        filtered.as_slice()
    } else {
        sites
    };
    let mut saw_unjoinable = false;
    for (rel, span) in candidates {
        let Some(file_spans) = spans_by_rel.get(&norm_rel(rel)).and_then(|s| s.as_ref()) else {
            continue;
        };
        let Some(span) = span else { continue };
        if let Some(target) = containing_symbol(file_spans, span) {
            return TargetResolution::Exact(target);
        }
        saw_unjoinable = true;
    }
    if saw_unjoinable {
        return TargetResolution::Dropped;
    }
    TargetResolution::Unresolved
}

/// Return edge rows and anomaly status for one document's occurrences.
fn plan_document(
    doc: &proto::Document,
    spans_by_rel: &HashMap<String, Option<FileSpans>>,
    def_sites: &HashMap<String, Vec<(String, Option<Span>)>>,
    symbol_kinds: &HashMap<String, i32>,
    external_symbols: &HashSet<String>,
    record: &mut ImportRecord,
) -> (Vec<EdgeRow>, bool) {
    let rel = norm_rel(&doc.relative_path);
    let Some(file_spans) = spans_by_rel.get(&rel).and_then(|s| s.as_ref()) else {
        return (Vec::new(), false);
    };
    let mut checked_total = 0usize;
    let mut checked_kept = 0usize;
    let mut rows: Vec<EdgeRow> = Vec::new();
    for occ in &doc.occurrences {
        if occ.symbol_roles & ROLE_DEFINITION != 0 {
            continue;
        }
        let Some(span) = occurrence_span(occ) else {
            checked_total += 1;
            record.unjoined_occurrences += 1;
            continue;
        };
        let declared = innermost(&file_spans.spans, &span);
        let Some(source_id) = declared
            .clone()
            .or_else(|| containing_symbol(file_spans, &span))
        else {
            checked_total += 1;
            record.unjoined_occurrences += 1;
            continue;
        };
        // Module-owned occurrences sit out of the yield ratio.
        let module_fallback = declared.is_none();
        record.joined_occurrences += 1;

        let (target_id, resolution) =
            match resolve_target(spans_by_rel, def_sites, &occ.symbol, &rel) {
                TargetResolution::Dropped => {
                    record.unjoined_occurrences += 1;
                    if !module_fallback {
                        checked_total += 1;
                    }
                    continue;
                }
                TargetResolution::Exact(target) => (Some(target), "exact"),
                TargetResolution::Unresolved
                    if external_symbols.contains(&occ.symbol)
                        || (is_package_scheme_symbol(&occ.symbol)
                            && !def_sites.contains_key(&occ.symbol)) =>
                {
                    (None, "external")
                }
                TargetResolution::Unresolved => (None, "unresolved"),
            };

        if !module_fallback {
            checked_total += 1;
            checked_kept += 1;
        }
        let kind = edge_kind(occ, symbol_kinds);
        if kind == "calls" {
            record.calls += 1;
        } else {
            record.references += 1;
        }
        match resolution {
            "external" => record.external += 1,
            "unresolved" => record.unresolved += 1,
            _ => record.exact += 1,
        }
        rows.push(EdgeRow {
            id: new_id(),
            source_id,
            target_id,
            target_name: terminal_name(&occ.symbol),
            kind,
            line: span[0] + 1, // tree-sitter lines are 1-based
            column: span[2],
            resolution,
        });
    }
    // Yield is kept / (kept + unjoined) over declared-symbol and out-of-bounds occurrences.
    let anomalous = checked_total > 0
        && (checked_kept as f64) / (checked_total as f64) < JOIN_ANOMALY_THRESHOLD;
    (rows, anomalous)
}

/// (kind, line) -> tree-sitter (target_id, resolution) call/reference sites of one file.
type TsSites = HashMap<(String, Option<i64>), Vec<(Option<String>, Option<String>)>>;

/// Package-manager scheme prefix (`scip-java maven …`): the fallback
/// dependency signal for indexers that leave `external_symbols` empty.
/// Only symbols without an in-index definition site classify as external.
fn is_package_scheme_symbol(symbol: &str) -> bool {
    symbol.starts_with("scip-") && symbol != "scip-"
}

/// Return disagreements and upgrades for SCIP edges by kind and line.
fn count_disagreements(
    conn: &Connection,
    file_id: &str,
    rows: &[EdgeRow],
) -> Result<(usize, usize), String> {
    let mut stmt = conn.prepare(TS_SITES_SQL).map_err(|e| e.to_string())?;
    let mut sites: TsSites = HashMap::new();
    let mapped = stmt
        .query_map([file_id], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<i64>>(1)?,
                row.get::<_, Option<String>>(2)?,
                row.get::<_, Option<String>>(3)?,
            ))
        })
        .map_err(|e| e.to_string())?;
    for row in mapped {
        let (kind, line, target_id, resolution) = row.map_err(|e| e.to_string())?;
        sites
            .entry((kind, line))
            .or_default()
            .push((target_id, resolution));
    }

    let mut disagreements = 0usize;
    let mut upgrades = 0usize;
    for row in rows {
        let Some(matches) = sites.get(&(row.kind.to_string(), Some(row.line))) else {
            continue;
        };
        if row.resolution == "exact"
            && matches.iter().any(|(_, res)| {
                res.as_deref()
                    .is_some_and(|r| r == "ambiguous" || r == "unresolved")
            })
        {
            upgrades += 1;
        }
        if let Some(target) = &row.target_id
            && matches
                .iter()
                .any(|(tid, _)| tid.as_deref().is_some_and(|t| t != target))
        {
            disagreements += 1;
        }
    }
    Ok((disagreements, upgrades))
}

/// Apply anomaly skip rows, clear resolved anomaly rows, and replace file edges atomically.
fn write_overlay(
    conn: &Connection,
    anomaly_rows: &[(String, String)],
    clear_anomaly_rows: &[(String, String)],
    delete_file_ids: &[String],
    kept_rows: &[EdgeRow],
) -> Result<(), String> {
    conn.execute_batch("SAVEPOINT scip_import")
        .map_err(|e| e.to_string())?;
    let apply = (|| -> Result<(), String> {
        for (repo_id, path) in anomaly_rows {
            replace_skip_row(conn, repo_id, path, SKIP_JOIN_ANOMALY)?;
        }
        for (repo_id, path) in clear_anomaly_rows {
            conn.execute(
                DELETE_PRIOR_SKIP,
                rusqlite::params![repo_id, path, SKIP_JOIN_ANOMALY],
            )
            .map_err(|e| e.to_string())?;
        }
        for file_id in delete_file_ids {
            conn.execute(DELETE_FILE_CALLREF_EDGES, rusqlite::params![file_id])
                .map_err(|e| e.to_string())?;
        }
        for row in kept_rows {
            conn.execute(
                INSERT_EDGE,
                rusqlite::params![
                    row.id,
                    row.source_id,
                    row.target_id,
                    row.target_name,
                    row.kind,
                    row.line,
                    row.column,
                    row.resolution
                ],
            )
            .map_err(|e| e.to_string())?;
        }
        Ok(())
    })();
    match apply {
        Ok(()) => conn
            .execute_batch("RELEASE scip_import")
            .map_err(|e| e.to_string()),
        Err(e) => {
            let _ = conn.execute_batch("ROLLBACK TO scip_import; RELEASE scip_import;");
            Err(e)
        }
    }
}

/// Import one .scip index as an edges-only overlay onto the built graph; returns the import record.
pub fn import_scip_file(
    conn: &Connection,
    scip_path: &str,
    workspace: &str,
) -> Result<ImportRecord, String> {
    import_scip_file_opts(conn, scip_path, workspace, false)
}

/// Overlay-path import: with `stale_guard`, documents whose file mtime is
/// newer than the index keep their tree-sitter edges. Replaced edges flag the
/// closure stale; a caller that rebuilds it in the same command clears that.
pub fn import_scip_file_opts(
    conn: &Connection,
    scip_path: &str,
    workspace: &str,
    stale_guard: bool,
) -> Result<ImportRecord, String> {
    if let Ok(meta) = std::fs::metadata(scip_path)
        && meta.len() > MAX_INDEX_BYTES
    {
        replace_skip_row(conn, "", scip_path, SKIP_INDEX_TOO_LARGE)?;
        return Err(format!(
            "SCIP index exceeds the {} MiB read cap: {scip_path} ({} bytes)",
            MAX_INDEX_BYTES / (1024 * 1024),
            meta.len()
        ));
    }
    // An unreadable index is a bad path, not a bad index: no skip row.
    let bytes = read_index(scip_path)?;
    let index = match proto::Index::decode(bytes.as_slice()) {
        Ok(index) => index,
        Err(e) => {
            record_parse_error(conn, scip_path)?;
            return Err(format!("corrupt SCIP index: {scip_path} ({e})"));
        }
    };

    let mut record = ImportRecord {
        index: scip_path.to_string(),
        documents: index.documents.len(),
        ..ImportRecord::default()
    };

    // Whole-index validate pass: target kinds and definition sites, no writes.
    let unspecified = proto::symbol_information::Kind::UnspecifiedKind as i32;
    let mut symbol_kinds: HashMap<String, i32> = index
        .external_symbols
        .iter()
        .filter(|info| info.kind != unspecified)
        .map(|info| (info.symbol.clone(), info.kind))
        .collect();
    let external_symbols: HashSet<String> = index
        .external_symbols
        .iter()
        .map(|info| info.symbol.clone())
        .collect();
    let index_mtime = std::fs::metadata(scip_path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs_f64());
    let mut def_sites: HashMap<String, Vec<(String, Option<Span>)>> = HashMap::new();
    for doc in &index.documents {
        for info in &doc.symbols {
            if info.kind != unspecified {
                symbol_kinds.insert(info.symbol.clone(), info.kind);
            }
        }
        for occ in &doc.occurrences {
            if occ.symbol_roles & ROLE_DEFINITION != 0 {
                def_sites
                    .entry(occ.symbol.clone())
                    .or_default()
                    .push((doc.relative_path.clone(), occurrence_span(occ)));
            }
        }
    }

    // Match every document against preloaded files before planning: an abort leaves no partial overlay.
    let repo_ids = workspace_repo_ids(conn, workspace)?;
    let document_paths: HashSet<String> = index
        .documents
        .iter()
        .map(|doc| norm_rel(&doc.relative_path))
        .collect();
    let files_by_path = load_admissible_files(conn, &repo_ids, &document_paths)?;
    let mut spans_stmt = conn.prepare(SYMBOL_SPANS_SQL).map_err(|e| e.to_string())?;
    let mut spans_by_rel: HashMap<String, Option<FileSpans>> = HashMap::new();
    let mut covered_file_ids: HashMap<String, String> = HashMap::new();
    let mut covered_repo_ids: HashMap<String, String> = HashMap::new();
    let mut stale_rels: HashSet<String> = HashSet::new();
    for doc in &index.documents {
        let rel = norm_rel(&doc.relative_path);
        match match_document_path(&files_by_path, &rel, &repo_ids) {
            None => {
                spans_by_rel.insert(rel, None);
                record.skipped_documents += 1;
            }
            Some(file) => {
                let mut spans: Vec<SpanRow> = Vec::new();
                let mut module_id: Option<String> = None;
                let mapped = spans_stmt
                    .query_map([&file.id], |row| {
                        Ok((
                            row.get::<_, String>(0)?,
                            row.get::<_, String>(1)?,
                            row.get::<_, i64>(2)?,
                            row.get::<_, i64>(3)?,
                        ))
                    })
                    .map_err(|e| e.to_string())?;
                for row in mapped.filter_map(Result::ok) {
                    let (id, kind, line_start, line_end) = row;
                    if kind == "module" {
                        module_id.get_or_insert(id);
                    } else {
                        spans.push((id, line_start, line_end));
                    }
                }
                spans_by_rel.insert(
                    rel.clone(),
                    Some(FileSpans {
                        spans,
                        module_id,
                        line_count: file.line_count,
                    }),
                );
                if stale_guard
                    && let Some(index_mtime) = index_mtime
                    && file.mtime.is_some_and(|t| t > index_mtime)
                {
                    // Stale documents join as targets but plan no rows and keep tree-sitter edges.
                    stale_rels.insert(rel);
                    record.stale_documents += 1;
                    continue;
                }
                covered_file_ids.insert(rel.clone(), file.id.clone());
                covered_repo_ids.insert(rel, file.repo_id.clone());
                record.matched_documents += 1;
            }
        }
    }
    drop(spans_stmt);

    let mut planned: Vec<(String, bool, Vec<EdgeRow>)> = Vec::new();
    for doc in &index.documents {
        let rel = norm_rel(&doc.relative_path);
        if stale_rels.contains(&rel) {
            continue;
        }
        let (rows, anomalous) = plan_document(
            doc,
            &spans_by_rel,
            &def_sites,
            &symbol_kinds,
            &external_symbols,
            &mut record,
        );
        planned.push((rel, anomalous, rows));
    }

    // Read phase: every fallible step runs before the first write.
    let mut anomaly_rows: Vec<(String, String)> = Vec::new();
    let mut clear_anomaly_rows: Vec<(String, String)> = Vec::new();
    let mut kept_rows: Vec<EdgeRow> = Vec::new();
    let mut delete_file_ids: Vec<String> = Vec::new();
    for (rel, anomalous, rows) in planned {
        let Some(matched_id) = covered_file_ids.get(&rel) else {
            continue;
        };
        let repo_id = covered_repo_ids.get(&rel).cloned().unwrap_or_default();
        if anomalous {
            anomaly_rows.push((repo_id, rel));
            record.join_anomalies += 1;
            continue;
        }
        // A non-anomalous verdict retires the document's earlier anomaly row.
        clear_anomaly_rows.push((repo_id, rel));
        if rows.is_empty() {
            // Keep tree-sitter edges when the document produces no replacement rows.
            continue;
        }
        let (disagreements, upgrades) = count_disagreements(conn, matched_id, &rows)?;
        record.disagreements += disagreements;
        record.upgrades += upgrades;
        delete_file_ids.push(matched_id.clone());
        kept_rows.extend(rows);
    }
    write_overlay(
        conn,
        &anomaly_rows,
        &clear_anomaly_rows,
        &delete_file_ids,
        &kept_rows,
    )?;
    if !delete_file_ids.is_empty() {
        crate::state::mark_closure_stale(conn);
        crate::state::mark_derived_stale(conn);
    }
    record.edges = kept_rows.len();
    Ok(record)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn terminal_name_matches_label_table() {
        let cases: &[(&str, &str)] = &[
            ("scip-python pypi util 1.0.0/util.py/add( f).", "f"),
            (
                "scip-java maven x 1.0.0 com/example/Foo#bar(Params).",
                "Foo#bar(Params",
            ),
            ("local util.py:1:1-4", "py:1:1-4"),
            ("no-symbols-at-all", "no-symbols-at-all"),
            ("scip-swift scip_module.Foo.method()", "method"),
            ("rust-analyzer cargo util 1.0.0/src/util.rs add(8, f)", "f"),
            ("", ""),
            ("a.b.", "b"),
        ];
        for (symbol, expected) in cases {
            assert_eq!(&terminal_name(symbol), expected, "symbol {symbol:?}");
        }
    }

    #[test]
    fn norm_rel_separator_canonicalization() {
        assert_eq!(norm_rel("a\\b\\c.py"), "a/b/c.py");
        assert_eq!(norm_rel("already/normal.py"), "already/normal.py");
        assert_eq!(norm_rel(""), "");
    }

    #[test]
    fn innermost_containment_is_one_based() {
        let spans = vec![("inner".to_string(), 4, 4), ("outer".to_string(), 2, 6)];
        assert_eq!(innermost(&spans, &[3, 3, 0, 1]).as_deref(), Some("inner"));
        assert_eq!(innermost(&spans, &[5, 5, 0, 1]).as_deref(), Some("outer"));
        assert_eq!(innermost(&spans, &[6, 6, 0, 1]), None);
        assert_eq!(innermost(&spans, &[1, 5, 0, 1]).as_deref(), Some("outer"));
    }

    #[test]
    fn callable_descriptor_recognizes_methods_and_macros_only() {
        assert!(has_callable_descriptor("python . len()."));
        assert!(has_callable_descriptor(
            "scip-java maven x 1.0.0 com/example/Foo#bar(+1)."
        ));
        assert!(has_callable_descriptor(
            "scip-java maven x 1.0.0 com/example/Foo#`<init>`()."
        ));
        assert!(has_callable_descriptor(
            "scip-python pypi app 1.0.0/pkg/app.py/ghost( f)."
        ));
        assert!(has_callable_descriptor(
            "rust-analyzer cargo core 1.0.0 macros/assert!"
        ));
        assert!(!has_callable_descriptor(
            "scip-java maven x 1.0.0 com/example/Foo#bar().(param)"
        ));
        assert!(!has_callable_descriptor(
            "scip-python pypi app 1.0.0/pkg/app.py/Klass."
        ));
        assert!(!has_callable_descriptor("scip-go go . . os/pkg#File.Read."));
        assert!(!has_callable_descriptor("scip-x pkg 1.0.0/Utils:"));
        assert!(!has_callable_descriptor("local app.py:1:1-2"));
        assert!(!has_callable_descriptor("scip-x pkg 1.0.0/()."));
        assert!(!has_callable_descriptor("scip-x pkg 1.0.0/prefix/!"));
    }

    #[test]
    fn edge_kind_prefers_a_stated_kind_then_syntax_then_descriptor() {
        let kinds: HashMap<String, i32> = [
            ("scip-x pkg 1.0.0/typed_fn.".to_string(), 17),
            ("scip-x pkg 1.0.0/typed_class.".to_string(), 7),
            ("scip-x pkg 1.0.0/typed_method_shaped.".to_string(), 7),
        ]
        .into_iter()
        .collect();
        let kind_of = |symbol: &str, syntax_kind: i32| {
            edge_kind(
                &proto::Occurrence {
                    symbol: symbol.to_string(),
                    syntax_kind,
                    ..proto::Occurrence::default()
                },
                &kinds,
            )
        };
        assert_eq!(kind_of("scip-x pkg 1.0.0/typed_fn.", 0), "calls");
        assert_eq!(kind_of("scip-x pkg 1.0.0/typed_class.", 0), "references");
        // A stated kind outranks both the descriptor shape and the syntax kind.
        assert_eq!(
            kind_of(
                "scip-x pkg 1.0.0/typed_method_shaped.",
                proto::SyntaxKind::IdentifierFunction as i32
            ),
            "references"
        );
        // No stated kind: the occurrence's syntax kind decides.
        assert_eq!(
            kind_of(
                "scip-x pkg 1.0.0/untyped_term.",
                proto::SyntaxKind::IdentifierFunction as i32
            ),
            "calls"
        );
        assert_eq!(
            kind_of(
                "scip-x pkg 1.0.0/untyped_term.",
                proto::SyntaxKind::IdentifierMacro as i32
            ),
            "calls"
        );
        // No stated kind, no syntax kind: the descriptor shape decides.
        assert_eq!(kind_of("scip-x pkg 1.0.0/untyped_fn().", 0), "calls");
        assert_eq!(kind_of("scip-x pkg 1.0.0/untyped_term.", 0), "references");
    }

    #[test]
    fn containing_symbol_falls_back_to_the_module_within_the_file() {
        let spans = FileSpans {
            spans: vec![("inner".to_string(), 4, 4), ("outer".to_string(), 2, 6)],
            module_id: Some("module".to_string()),
            line_count: Some(10),
        };
        assert_eq!(
            containing_symbol(&spans, &[3, 3, 0, 1]).as_deref(),
            Some("inner")
        );
        assert_eq!(
            containing_symbol(&spans, &[0, 0, 0, 1]).as_deref(),
            Some("module")
        );
        assert_eq!(
            containing_symbol(&spans, &[8, 9, 0, 1]).as_deref(),
            Some("module")
        );
        // Past the last line the index no longer describes this file.
        assert_eq!(containing_symbol(&spans, &[10, 10, 0, 1]), None);
        let no_module = FileSpans {
            module_id: None,
            ..spans
        };
        assert_eq!(containing_symbol(&no_module, &[0, 0, 0, 1]), None);
    }

    #[test]
    fn preloaded_file_map_matches_unique_skips_ambiguous_and_prefers_scanned() {
        let dir = std::env::temp_dir().join(format!("cairn-scip-files-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let conn = cairn_store::schema::open_initialized(&dir.join("s.kg")).expect("open");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES
                 ('repo-a', 'repo-a', 'a'),
                 ('',       'legacy', '.'),
                 ('repo-b', 'repo-b', 'b'),
                 ('other',  'other',  'o');
             INSERT INTO files (id, repo_id, path, language, line_count, mtime) VALUES
                 ('fa-uniq',   'repo-a', 'a.py',      'python', 12, 10.0),
                 ('fa-legacy', '',       'both.py',   'python', 8,  10.0),
                 ('fa-scan',   'repo-a', 'both.py',   'python', 9,  20.0),
                 ('fa-amb',    'repo-a', 'shared.py', 'python', 5,  10.0),
                 ('fb-amb',    'repo-b', 'shared.py', 'python', 5,  10.0),
                 ('fo-other',  'other',  'ext.py',    'python', 5,  10.0),
                 ('fa-unused', 'repo-a', 'unused.py', 'python', 5,  10.0);",
        )
        .expect("seed");

        let repo_ids = vec![
            vec!["repo-a".to_string(), "".to_string()],
            vec!["repo-b".to_string()],
        ];
        let document_paths: HashSet<String> = ["a.py", "both.py", "shared.py", "ext.py"]
            .into_iter()
            .map(str::to_string)
            .collect();
        let map = load_admissible_files(&conn, &repo_ids, &document_paths).expect("preload");
        assert!(
            !map.contains_key("ext.py"),
            "a repo outside the workspace must be omitted"
        );
        assert!(
            !map.contains_key("unused.py"),
            "only document paths are retained"
        );

        let uniq = match_document_path(&map, "a.py", &repo_ids).expect("unique");
        assert_eq!(uniq.id, "fa-uniq");
        assert_eq!(uniq.line_count, Some(12));

        let preferred = match_document_path(&map, "both.py", &repo_ids).expect("scanned wins");
        assert_eq!(preferred.id, "fa-scan");
        assert_eq!(preferred.repo_id, "repo-a");

        assert!(match_document_path(&map, "shared.py", &repo_ids).is_none());
        assert!(match_document_path(&map, "ext.py", &repo_ids).is_none());
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Workspace holding one git repo with two python files and a store whose
    /// graph matches `tests/fixtures/scip/sample.scip`; returns (ws, conn).
    fn sample_workspace(tag: &str) -> (std::path::PathBuf, Connection) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let ws =
            std::env::temp_dir().join(format!("cairn-scip-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(ws.join("pkg")).expect("temp dir");
        std::fs::create_dir_all(ws.join(".git")).expect("git marker");
        std::fs::write(
            ws.join("pkg").join("util.py"),
            "def add(a, b):\n    return a + b\n",
        )
        .expect("util");
        std::fs::write(
            ws.join("pkg").join("app.py"),
            "def main():\n    return add(1, 2)\n",
        )
        .expect("app");
        let conn = cairn_store::schema::open_initialized(&ws.join("store.kg")).expect("store");
        let repo_id = scanner::discover_repo_records(ws.to_str().expect("utf8 ws"))
            .expect("discover")
            .into_iter()
            .next()
            .expect("one repo")
            .repo_id;
        conn.execute_batch(&format!(
            "INSERT INTO repos (id, name, path) VALUES ('{repo_id}', '{repo_id}', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES
                 ('f-util', '{repo_id}', 'pkg/util.py', 'python'),
                 ('f-app',  '{repo_id}', 'pkg/app.py',  'python');
             INSERT INTO symbols (id, file_id, name, kind, line_start, line_end, column_start, column_end) VALUES
                 ('s-add',    'f-util', 'add',    'function', 2, 3,  0, 100),
                 ('s-helper', 'f-util', 'helper', 'function', 6, 7,  0, 100),
                 ('s-main',   'f-app',  'main',   'function', 4, 5,  0, 100),
                 ('s-klass',  'f-app',  'Klass',  'class',    8, 12, 0, 100),
                 ('s-method', 'f-app',  'method', 'method',   9, 9,  4, 10);
             INSERT INTO closure_state (key, value) VALUES ('stale', '0');"
        ))
        .expect("seed graph");
        (ws, conn)
    }

    fn closure_stale(conn: &Connection) -> String {
        conn.query_row(
            "SELECT value FROM closure_state WHERE key = 'stale'",
            [],
            |r| r.get(0),
        )
        .expect("stale marker")
    }

    #[test]
    fn an_unreadable_index_names_its_path_and_records_no_skip_row() {
        let (ws, conn) = sample_workspace("unreadable");
        let missing = ws.join("absent.scip");
        let err = import_scip_file(
            &conn,
            missing.to_str().expect("utf8 path"),
            ws.to_str().expect("utf8 ws"),
        )
        .expect_err("an unreadable index must fail");
        assert!(
            err.contains("absent.scip"),
            "the error must name the file: {err}"
        );
        let skips: i64 = conn
            .query_row("SELECT COUNT(*) FROM skipped_files", [], |r| r.get(0))
            .expect("count");
        assert_eq!(skips, 0, "a path that cannot be read is not a bad index");
        drop(conn);
        let _ = std::fs::remove_dir_all(&ws);
    }

    #[test]
    fn a_written_overlay_flags_the_closure_stale() {
        let (ws, conn) = sample_workspace("overlay-stale");
        let sample = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/scip/sample.scip");
        let record = import_scip_file(
            &conn,
            sample.to_str().expect("utf8 path"),
            ws.to_str().expect("utf8 ws"),
        )
        .expect("import");
        assert!(record.edges > 0, "the fixture must replace edges");
        assert_eq!(closure_stale(&conn), "1");

        // An index that replaces nothing leaves the marker alone.
        conn.execute(
            "UPDATE closure_state SET value = '0' WHERE key = 'stale'",
            [],
        )
        .expect("fresh marker");
        let empty_ws = ws.join("empty");
        std::fs::create_dir_all(empty_ws.join(".git")).expect("git marker");
        let record = import_scip_file(
            &conn,
            sample.to_str().expect("utf8 path"),
            empty_ws.to_str().expect("utf8 ws"),
        )
        .expect("import");
        assert_eq!(record.edges, 0);
        assert_eq!(closure_stale(&conn), "0");
        drop(conn);
        let _ = std::fs::remove_dir_all(&ws);
    }
}
