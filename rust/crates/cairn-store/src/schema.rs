//! Schema DDL: base tables plus the additive-migration column order.

use std::path::Path;
use std::time::Duration;

use rusqlite::{Connection, OpenFlags, OptionalExtension};

/// Structural edges followed by default; service edges need opt-in.
pub const STRUCTURAL_EDGE_KINDS: [&str; 4] = ["call", "calls", "extends", "implements"];

/// Splitter version stamped on every stored passage vector.
pub const SPLIT_VER: i64 = 1;

/// Base DDL; column definitions and their order are the store contract (pinned by the rust/golden dumps).
pub const SCHEMA_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS repos (
    id TEXT PRIMARY KEY,
    name TEXT NOT NULL,
    path TEXT NOT NULL,
    language TEXT,
    git_remote TEXT,
    indexed_at TIMESTAMP
);

CREATE TABLE IF NOT EXISTS files (
    id TEXT PRIMARY KEY,
    repo_id TEXT NOT NULL REFERENCES repos(id),
    path TEXT NOT NULL,
    language TEXT NOT NULL,
    hash TEXT,
    line_count INTEGER,
    indexed_at TIMESTAMP,
    UNIQUE(repo_id, path)
);

CREATE TABLE IF NOT EXISTS symbols (
    id TEXT PRIMARY KEY,
    file_id TEXT NOT NULL REFERENCES files(id),
    name TEXT NOT NULL,
    qualified_name TEXT,
    kind TEXT NOT NULL,
    line_start INTEGER,
    line_end INTEGER,
    column_start INTEGER,
    column_end INTEGER,
    docstring TEXT,
    modifiers TEXT
);

CREATE TABLE IF NOT EXISTS edges (
    id TEXT PRIMARY KEY,
    source_id TEXT NOT NULL REFERENCES symbols(id),
    target_id TEXT REFERENCES symbols(id),
    target_name TEXT,
    kind TEXT NOT NULL,
    line INTEGER,
    column INTEGER
);

CREATE TABLE IF NOT EXISTS imports (
    id TEXT PRIMARY KEY,
    file_id TEXT NOT NULL REFERENCES files(id),
    imported_path TEXT NOT NULL,
    resolved_symbol_id TEXT REFERENCES symbols(id),
    line INTEGER
);

CREATE INDEX IF NOT EXISTS idx_symbols_name ON symbols(name);
CREATE INDEX IF NOT EXISTS idx_symbols_qualified ON symbols(qualified_name);
CREATE INDEX IF NOT EXISTS idx_symbols_file ON symbols(file_id);
CREATE INDEX IF NOT EXISTS idx_symbols_kind ON symbols(kind);
CREATE INDEX IF NOT EXISTS idx_edges_source ON edges(source_id);
CREATE INDEX IF NOT EXISTS idx_edges_target ON edges(target_id);
CREATE INDEX IF NOT EXISTS idx_edges_kind ON edges(kind);
CREATE INDEX IF NOT EXISTS idx_files_repo ON files(repo_id);

CREATE VIRTUAL TABLE IF NOT EXISTS symbols_fts USING fts5(
    name,
    qualified_name,
    docstring,
    content='symbols',
    content_rowid='rowid',
    tokenize='unicode61'
);
CREATE TRIGGER IF NOT EXISTS symbols_ai AFTER INSERT ON symbols BEGIN
    INSERT INTO symbols_fts(rowid, name, qualified_name, docstring)
    VALUES (new.rowid, new.name, new.qualified_name, new.docstring);
END;
CREATE TRIGGER IF NOT EXISTS symbols_ad AFTER DELETE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified_name, docstring)
    VALUES ('delete', old.rowid, old.name, old.qualified_name, old.docstring);
END;
CREATE TRIGGER IF NOT EXISTS symbols_au AFTER UPDATE ON symbols BEGIN
    INSERT INTO symbols_fts(symbols_fts, rowid, name, qualified_name, docstring)
    VALUES ('delete', old.rowid, old.name, old.qualified_name, old.docstring);
    INSERT INTO symbols_fts(rowid, name, qualified_name, docstring)
    VALUES (new.rowid, new.name, new.qualified_name, new.docstring);
END;

CREATE TABLE IF NOT EXISTS term_df (
    token TEXT PRIMARY KEY,
    symbol_df INTEGER,
    n_symbols INTEGER
);

CREATE TABLE IF NOT EXISTS memory_refs (
    id TEXT PRIMARY KEY,
    memory_path TEXT NOT NULL,
    session_id TEXT NOT NULL,
    referenced_at TIMESTAMP NOT NULL,
    context TEXT
);
CREATE INDEX IF NOT EXISTS idx_memory_refs_path ON memory_refs(memory_path);
CREATE INDEX IF NOT EXISTS idx_memory_refs_session ON memory_refs(session_id);

CREATE TABLE IF NOT EXISTS memory_failure_signatures (
    sig         TEXT PRIMARY KEY,
    tool_name   TEXT NOT NULL,
    occurrences INTEGER NOT NULL DEFAULT 1,
    first_seen  TIMESTAMP NOT NULL,
    last_seen   TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS parse_errors (
    id TEXT PRIMARY KEY,
    file_path TEXT NOT NULL,
    repo_id TEXT NOT NULL REFERENCES repos(id),
    error_message TEXT,
    stack_trace TEXT,
    timestamp TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_parse_errors_repo ON parse_errors(repo_id);

CREATE TABLE IF NOT EXISTS skipped_files (
    id TEXT PRIMARY KEY,
    repo_id TEXT NOT NULL,
    path TEXT NOT NULL,
    reason TEXT NOT NULL,
    size_bytes INTEGER,
    recorded_at TIMESTAMP
);
CREATE INDEX IF NOT EXISTS idx_skipped_repo ON skipped_files(repo_id);
CREATE INDEX IF NOT EXISTS idx_skipped_reason ON skipped_files(reason);
CREATE INDEX IF NOT EXISTS idx_skipped_path ON skipped_files(path);

CREATE INDEX IF NOT EXISTS idx_imports_file ON imports(file_id);
CREATE INDEX IF NOT EXISTS idx_imports_path ON imports(imported_path);
CREATE INDEX IF NOT EXISTS idx_imports_resolved ON imports(resolved_symbol_id);

CREATE TABLE IF NOT EXISTS embeddings (
    symbol_id TEXT NOT NULL REFERENCES symbols(id),
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    chunk TEXT NOT NULL,
    embedded_at TIMESTAMP,
    PRIMARY KEY (symbol_id, model)
);
CREATE INDEX IF NOT EXISTS idx_embeddings_model ON embeddings(model);

CREATE TABLE IF NOT EXISTS embeddings_mv (
    symbol_id TEXT NOT NULL REFERENCES symbols(id),
    model TEXT NOT NULL,
    vector_kind TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    chunk TEXT NOT NULL,
    content_hash TEXT,
    embedded_at TIMESTAMP,
    PRIMARY KEY (symbol_id, model, vector_kind)
);
CREATE INDEX IF NOT EXISTS idx_embeddings_mv_model ON embeddings_mv(model);

CREATE TABLE IF NOT EXISTS knowledge_embeddings (
    doc_id TEXT NOT NULL,
    chunk_index INTEGER NOT NULL DEFAULT 0,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    chunk TEXT NOT NULL,
    embedded_at TIMESTAMP,
    PRIMARY KEY (doc_id, chunk_index, model)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_embeddings_model ON knowledge_embeddings(model);

CREATE TABLE IF NOT EXISTS knowledge_edges (
    doc_id TEXT NOT NULL,
    related_id TEXT NOT NULL,
    relation TEXT NOT NULL,
    kind TEXT NOT NULL,
    provenance TEXT,
    created_at REAL,
    PRIMARY KEY (doc_id, related_id, relation, kind)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_edges_doc ON knowledge_edges(doc_id);
CREATE INDEX IF NOT EXISTS idx_knowledge_edges_related ON knowledge_edges(related_id);
CREATE INDEX IF NOT EXISTS idx_knowledge_edges_relation ON knowledge_edges(relation);

CREATE TABLE IF NOT EXISTS knowledge_doc_refs (
    doc_id TEXT NOT NULL,
    ref TEXT NOT NULL,
    ref_kind TEXT NOT NULL,
    verified INTEGER NOT NULL DEFAULT 0,
    PRIMARY KEY (doc_id, ref, ref_kind)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_doc_refs_doc ON knowledge_doc_refs(doc_id);
CREATE INDEX IF NOT EXISTS idx_knowledge_doc_refs_ref ON knowledge_doc_refs(ref);

CREATE TABLE IF NOT EXISTS knowledge_code_links (
    doc_id TEXT NOT NULL,
    target_kind TEXT NOT NULL,              -- symbol, file or folder
    path TEXT NOT NULL,                     -- from the workspace: path of the repository plus path of the file
    name TEXT NOT NULL DEFAULT '',          -- qualified name of a symbol
    line INTEGER,
    origin TEXT NOT NULL,
    PRIMARY KEY (doc_id, target_kind, path, name)
);
CREATE INDEX IF NOT EXISTS idx_knowledge_code_links_path ON knowledge_code_links(path);

CREATE TABLE IF NOT EXISTS memory_embeddings (
    doc_id TEXT NOT NULL,
    chunk_index INTEGER NOT NULL DEFAULT 0,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    chunk TEXT NOT NULL,
    embedded_at TIMESTAMP,
    PRIMARY KEY (doc_id, chunk_index, model)
);
CREATE INDEX IF NOT EXISTS idx_memory_embeddings_model ON memory_embeddings(model);

CREATE TABLE IF NOT EXISTS document_embeddings (
    doc_id TEXT NOT NULL,
    passage_index INTEGER NOT NULL,
    model TEXT NOT NULL,
    dim INTEGER NOT NULL,
    vec BLOB NOT NULL,
    split_ver INTEGER NOT NULL DEFAULT 1,
    embedded_at TIMESTAMP,
    PRIMARY KEY (doc_id, passage_index, model)
);
CREATE INDEX IF NOT EXISTS idx_document_embeddings_model ON document_embeddings(model);

CREATE TABLE IF NOT EXISTS memory_validity (
    concept_id TEXT PRIMARY KEY,
    valid_from TEXT NOT NULL,
    valid_until TEXT,
    successor_symbol TEXT
);
CREATE INDEX IF NOT EXISTS idx_memory_validity_from ON memory_validity(valid_from);
CREATE INDEX IF NOT EXISTS idx_memory_validity_until ON memory_validity(valid_until);

CREATE TABLE IF NOT EXISTS dataflow (
    symbol TEXT NOT NULL,
    repo TEXT NOT NULL,
    within_repo TEXT,
    cross_repo TEXT,
    analysis_errors TEXT,
    updated TIMESTAMP,
    PRIMARY KEY (symbol, repo)
);

CREATE TABLE IF NOT EXISTS tool_metrics (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    tool_name TEXT NOT NULL,
    session_id TEXT NOT NULL DEFAULT 'unknown',
    invoked_at TIMESTAMP NOT NULL,
    duration_ms REAL,
    status TEXT NOT NULL DEFAULT 'ok',
    error_message TEXT,
    req_chars INTEGER,
    resp_chars INTEGER,
    args_summary TEXT,
    source TEXT NOT NULL DEFAULT 'mcp',
    truncated_from_chars INTEGER,
    truncated_to_chars INTEGER
);
CREATE INDEX IF NOT EXISTS idx_tool_metrics_tool ON tool_metrics(tool_name);
CREATE INDEX IF NOT EXISTS idx_tool_metrics_session ON tool_metrics(session_id);
CREATE INDEX IF NOT EXISTS idx_tool_metrics_invoked ON tool_metrics(invoked_at, id);

CREATE TABLE IF NOT EXISTS build_runs (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    kind TEXT NOT NULL,
    started_at TIMESTAMP NOT NULL,
    duration_s REAL,
    phase_timings TEXT,
    repos INTEGER, files INTEGER, symbols INTEGER, edges INTEGER,
    resolution_exact INTEGER, resolution_ambiguous INTEGER, resolution_unresolved INTEGER,
    parse_errors INTEGER, skipped INTEGER,
    workers INTEGER,
    session_id TEXT
);

CREATE TABLE IF NOT EXISTS repo_build_state (
    repo_id TEXT PRIMARY KEY,
    state TEXT NOT NULL,
    started_at TIMESTAMP NOT NULL
);

CREATE TABLE IF NOT EXISTS events (
    id INTEGER PRIMARY KEY AUTOINCREMENT,
    ts TIMESTAMP NOT NULL,
    name TEXT NOT NULL,
    session_id TEXT,
    attrs TEXT
);
CREATE INDEX IF NOT EXISTS idx_events_name ON events(name);
CREATE INDEX IF NOT EXISTS idx_events_ts ON events(ts);

CREATE TABLE IF NOT EXISTS transitive_edges (
    source_id TEXT NOT NULL,
    target_name TEXT NOT NULL,
    target_id TEXT,
    distance INTEGER NOT NULL,
    PRIMARY KEY (source_id, target_id, distance)
);

CREATE INDEX IF NOT EXISTS idx_transitive_source ON transitive_edges(source_id);
CREATE INDEX IF NOT EXISTS idx_transitive_target ON transitive_edges(target_name);
CREATE INDEX IF NOT EXISTS idx_transitive_distance ON transitive_edges(distance);

CREATE TABLE IF NOT EXISTS rationale (
    id TEXT PRIMARY KEY,
    file_id TEXT NOT NULL REFERENCES files(id),
    symbol_id TEXT REFERENCES symbols(id),
    line INTEGER NOT NULL,
    kind TEXT NOT NULL,
    text TEXT NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_rationale_file ON rationale(file_id);
CREATE INDEX IF NOT EXISTS idx_rationale_symbol ON rationale(symbol_id);

CREATE TABLE IF NOT EXISTS schema_meta (
    key TEXT PRIMARY KEY,
    value TEXT
);
"#;

/// Schema migrations in application order, `(name, SQL)`; each is recorded in `schema_meta`.
pub const MIGRATIONS: &[(&str, &str)] = &[
    (
        "edges.resolution",
        "ALTER TABLE edges ADD COLUMN resolution TEXT",
    ),
    ("files.size", "ALTER TABLE files ADD COLUMN size INTEGER"),
    ("files.mtime", "ALTER TABLE files ADD COLUMN mtime REAL"),
    (
        "closure_state.table",
        "CREATE TABLE IF NOT EXISTS closure_state (\n        key TEXT PRIMARY KEY,\n        value TEXT NOT NULL\n    )",
    ),
    (
        "symbols.metadata",
        "ALTER TABLE symbols ADD COLUMN metadata TEXT",
    ),
    (
        "embeddings.content_hash",
        "ALTER TABLE embeddings ADD COLUMN content_hash TEXT",
    ),
    (
        "symbols.parameters",
        "ALTER TABLE symbols ADD COLUMN parameters TEXT",
    ),
    (
        "symbols.return_type",
        "ALTER TABLE symbols ADD COLUMN return_type TEXT",
    ),
    (
        "symbols.parent_scope",
        "ALTER TABLE symbols ADD COLUMN parent_scope TEXT",
    ),
    (
        "symbols.imports_summary",
        "ALTER TABLE symbols ADD COLUMN imports_summary TEXT",
    ),
    ("symbols.body", "ALTER TABLE symbols ADD COLUMN body TEXT"),
    (
        "transitive_edges.target_id",
        "ALTER TABLE transitive_edges ADD COLUMN target_id TEXT",
    ),
    (
        "symbols.source",
        "ALTER TABLE symbols ADD COLUMN source TEXT",
    ),
    (
        "tool_metrics.req_chars",
        "ALTER TABLE tool_metrics ADD COLUMN req_chars INTEGER",
    ),
    (
        "tool_metrics.resp_chars",
        "ALTER TABLE tool_metrics ADD COLUMN resp_chars INTEGER",
    ),
    (
        "tool_metrics.args_summary",
        "ALTER TABLE tool_metrics ADD COLUMN args_summary TEXT",
    ),
    (
        "tool_metrics.source",
        "ALTER TABLE tool_metrics ADD COLUMN source TEXT NOT NULL DEFAULT 'mcp'",
    ),
    (
        "tool_metrics.truncated_from_chars",
        "ALTER TABLE tool_metrics ADD COLUMN truncated_from_chars INTEGER",
    ),
    (
        "tool_metrics.truncated_to_chars",
        "ALTER TABLE tool_metrics ADD COLUMN truncated_to_chars INTEGER",
    ),
    (
        "imports.local_alias",
        "ALTER TABLE imports ADD COLUMN local_alias TEXT",
    ),
    (
        "symbols.arity",
        "ALTER TABLE symbols ADD COLUMN arity INTEGER",
    ),
    ("edges.source", "ALTER TABLE edges ADD COLUMN source TEXT"),
    (
        "edges.ref_name",
        "ALTER TABLE edges ADD COLUMN ref_name TEXT",
    ),
    (
        "edges.receiver_type",
        "ALTER TABLE edges ADD COLUMN receiver_type TEXT",
    ),
    (
        "edges.call_arity",
        "ALTER TABLE edges ADD COLUMN call_arity INTEGER",
    ),
    ("pending_sync.drop", "DROP TABLE IF EXISTS pending_sync"),
    (
        "transitive_edges.key",
        "CREATE TABLE IF NOT EXISTS transitive_edges_new (
            source_id TEXT NOT NULL,
            target_name TEXT NOT NULL,
            target_id TEXT,
            distance INTEGER NOT NULL,
            PRIMARY KEY (source_id, target_id, distance)
        );
        INSERT OR IGNORE INTO transitive_edges_new (source_id, target_name, target_id, distance) \
            SELECT source_id, target_name, target_id, distance FROM transitive_edges; \
        DROP TABLE transitive_edges; \
        ALTER TABLE transitive_edges_new RENAME TO transitive_edges; \
        UPDATE closure_state SET value = '1' WHERE key = 'stale';",
    ),
    (
        "communities.drop",
        "DROP TABLE IF EXISTS symbol_communities; \
        DROP TABLE IF EXISTS communities; \
        DELETE FROM closure_state WHERE key = 'communities_stale';",
    ),
    (
        "agent_symbols.drop",
        "DROP INDEX IF EXISTS idx_agent_symbols_symbol_ts; \
        DROP TABLE IF EXISTS agent_symbols;",
    ),
    (
        "edges.resolution_basis",
        "ALTER TABLE edges ADD COLUMN resolution_basis TEXT",
    ),
];

/// Tables of declared types, routes and inferred links; a store without them is an older index.
pub(crate) const TYPE_LINK_TABLES: [&str; 3] = ["type_facts", "routes", "inferred_links"];

const TYPE_LINKS_SQL: &str = r#"
CREATE TABLE IF NOT EXISTS type_facts (
    kind TEXT NOT NULL,
    source_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    edge_id TEXT REFERENCES edges(id) ON DELETE SET NULL,
    line INTEGER NOT NULL,
    column INTEGER NOT NULL,
    member TEXT,
    type_name TEXT,
    module TEXT,
    default_import INTEGER NOT NULL,
    type_args INTEGER NOT NULL
);
CREATE INDEX IF NOT EXISTS idx_type_facts_source ON type_facts(source_id);
CREATE INDEX IF NOT EXISTS idx_type_facts_edge ON type_facts(edge_id);

CREATE TABLE IF NOT EXISTS routes (
    handler_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    method TEXT NOT NULL,
    path TEXT NOT NULL,
    line INTEGER NOT NULL,
    PRIMARY KEY (handler_id, line, method, path)
) WITHOUT ROWID;

CREATE TABLE IF NOT EXISTS inferred_links (
    source_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    line INTEGER NOT NULL,
    column INTEGER NOT NULL,
    member TEXT NOT NULL,
    target_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    type_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    impl_id TEXT NOT NULL REFERENCES symbols(id) ON DELETE CASCADE,
    PRIMARY KEY (source_id, line, column, target_id)
) WITHOUT ROWID;
CREATE INDEX IF NOT EXISTS idx_inferred_links_target ON inferred_links(target_id);
CREATE INDEX IF NOT EXISTS idx_inferred_links_type ON inferred_links(type_id);
CREATE INDEX IF NOT EXISTS idx_inferred_links_impl ON inferred_links(impl_id);
"#;

/// Create the type-fact, route and inferred-link tables (idempotent). Only for a store about to be
/// filled from scratch: their presence marks an index that holds these facts for every file.
pub fn create_type_links(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(TYPE_LINKS_SQL)
}

/// True when the store holds every table of [`create_type_links`]; false marks an older index.
pub fn has_type_links(conn: &Connection) -> bool {
    conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN (?1, ?2, ?3)",
        TYPE_LINK_TABLES,
        |row| row.get::<_, i64>(0),
    )
    .is_ok_and(|found| found == TYPE_LINK_TABLES.len() as i64)
}

pub(crate) const CODE_LINKS_TABLE: &str = "knowledge_code_links";

pub(crate) const LINK_STATE_KEY: &str = "entry_links";

/// State of the last link update; `None` before the first one and in a store without code links.
pub fn link_state(conn: &Connection) -> rusqlite::Result<Option<String>> {
    let tables: i64 = conn.query_row(
        "SELECT COUNT(*) FROM sqlite_master WHERE type = 'table' AND name IN ('schema_meta', ?1)",
        [CODE_LINKS_TABLE],
        |row| row.get(0),
    )?;
    if tables < 2 {
        return Ok(None);
    }
    conn.query_row(
        "SELECT value FROM schema_meta WHERE key = ?1",
        [LINK_STATE_KEY],
        |row| row.get(0),
    )
    .optional()
}

/// Record the state of a link update, replacing the previous one.
pub fn set_link_state(conn: &Connection, value: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO schema_meta (key, value) VALUES (?1, ?2)",
        [LINK_STATE_KEY, value],
    )?;
    Ok(())
}

fn migration_applied(conn: &Connection, key: &str) -> rusqlite::Result<bool> {
    conn.query_row("SELECT 1 FROM schema_meta WHERE key = ?", [key], |row| {
        row.get::<_, i64>(0)
    })
    .map(|_| true)
    .or_else(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => Ok(false),
        other => Err(other),
    })
}

fn record_migration(conn: &Connection, key: &str) -> rusqlite::Result<()> {
    conn.execute(
        "INSERT OR REPLACE INTO schema_meta (key, value) VALUES (?, 'applied')",
        [key],
    )?;
    Ok(())
}

/// Create tables/indexes/FTS (idempotent) and apply the migrations.
pub fn apply_schema(conn: &Connection) -> rusqlite::Result<()> {
    conn.execute_batch(SCHEMA_SQL)?;
    for (name, sql) in MIGRATIONS {
        if migration_applied(conn, name)? {
            continue;
        }
        // Duplicate-column on an already-migrated DB records the marker too.
        match conn.execute_batch(sql) {
            Ok(()) => record_migration(conn, name)?,
            Err(rusqlite::Error::SqliteFailure(e, msg))
                if e.code == rusqlite::ErrorCode::Unknown
                    && msg
                        .as_deref()
                        .is_some_and(|m| m.contains("duplicate column")) =>
            {
                record_migration(conn, name)?;
            }
            Err(e) => return Err(e),
        }
    }
    // A migration that rebuilds a table drops its indexes; the idempotent DDL restores them.
    conn.execute_batch(SCHEMA_SQL)?;
    conn.execute_batch(
        "CREATE INDEX IF NOT EXISTS idx_transitive_target_id ON transitive_edges(target_id)",
    )?;
    let version: i64 = conn.query_row("PRAGMA user_version", [], |r| r.get(0))?;
    if version != MIGRATIONS.len() as i64 {
        conn.pragma_update(None, "user_version", MIGRATIONS.len() as i32)?;
    }
    Ok(())
}

/// Open a store fully: writable pragmas and schema application (the writable counterpart of
/// `conn::open_read_only`; pragma-only opens use `conn::open_writable`).
pub fn open_initialized(path: &Path) -> Result<Connection, rusqlite::Error> {
    open_store(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
}

/// `open_initialized` over an existing store only: a missing file is an error
/// and no file is created; a store behind on migrations is brought up to date.
pub fn open_existing(path: &Path) -> Result<Connection, rusqlite::Error> {
    open_store(
        path,
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_NO_MUTEX
            | OpenFlags::SQLITE_OPEN_URI,
    )
}

/// Open `path` with `flags`, then apply the writable pragmas and the schema;
/// a non-empty file that is not a store is refused before anything is written.
fn open_store(path: &Path, flags: OpenFlags) -> Result<Connection, rusqlite::Error> {
    crate::conn::register_vec0();
    let conn = Connection::open_with_flags(path, flags)?;
    conn.busy_timeout(Duration::from_millis(crate::conn::DEFAULT_BUSY_TIMEOUT_MS))?;
    conn.execute_batch("PRAGMA foreign_keys = ON;")?;
    refuse_foreign_store(&conn, path)?;
    conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA mmap_size = 268435456;")?;
    apply_schema(&conn)?;
    Ok(conn)
}

/// Err when `path` is a non-empty database without the `schema_meta` table.
fn refuse_foreign_store(conn: &Connection, path: &Path) -> rusqlite::Result<()> {
    if !std::fs::metadata(path).is_ok_and(|meta| meta.len() > 0) {
        return Ok(());
    }
    conn.query_row(
        "SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'schema_meta'",
        [],
        |_| Ok(()),
    )
    .map_err(|e| match e {
        rusqlite::Error::QueryReturnedNoRows => rusqlite::Error::SqliteFailure(
            rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_NOTADB),
            Some(format!(
                "not a cairn store: {} holds no schema_meta table",
                path.display()
            )),
        ),
        other => other,
    })
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    fn temp_db(tag: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let dir = tempfile::Builder::new()
            .prefix(&format!("cairn-store-schema-{tag}-"))
            .tempdir()
            .expect("temp dir");
        let path = dir.path().join("t.kg");
        (dir, path)
    }

    #[test]
    fn open_existing_never_creates_and_brings_an_older_store_up_to_date() {
        let (_path_dir, path) = temp_db("existing");
        let dir = path.parent().expect("temp dir");
        let missing = dir.join("missing.kg");
        assert!(
            open_existing(&missing).is_err(),
            "a missing store must be an error"
        );
        assert!(!missing.exists(), "nothing may be created");

        // A store from before the migrations: the base DDL alone.
        Connection::open(&path)
            .expect("create")
            .execute_batch(SCHEMA_SQL)
            .expect("base ddl");
        let conn = open_existing(&path).expect("open existing");
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect("count") };
        assert_eq!(
            count("SELECT COUNT(*) FROM pragma_table_info('edges') WHERE name = 'resolution'"),
            1,
            "the migration must run"
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM schema_meta WHERE key = 'edges.resolution'"),
            1
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM sqlite_master WHERE name = 'closure_state'"),
            1
        );
        let journal: String = conn
            .query_row("PRAGMA journal_mode", [], |r| r.get(0))
            .expect("journal_mode");
        assert_eq!(journal.to_lowercase(), "wal");
        let pragma = |name: &str| -> i64 {
            conn.query_row(&format!("PRAGMA {name}"), [], |r| r.get(0))
                .expect("pragma")
        };
        assert_eq!(
            (
                pragma("foreign_keys"),
                pragma("mmap_size"),
                pragma("busy_timeout")
            ),
            (1, 268435456, 5000)
        );
        conn.close().expect("close");
    }

    #[test]
    fn opening_a_store_never_adds_the_type_link_tables() {
        let (_path_dir, path) = temp_db("type-links-old");
        Connection::open(&path)
            .expect("create")
            .execute_batch(SCHEMA_SQL)
            .expect("base ddl");
        let conn = open_existing(&path).expect("open older store");
        let new_tables = "SELECT COUNT(*) FROM sqlite_master \
                          WHERE name IN ('type_facts', 'routes', 'inferred_links')";
        let found: i64 = conn
            .query_row(new_tables, [], |r| r.get(0))
            .expect("count tables");
        assert_eq!(found, 0);
        assert!(!has_type_links(&conn));

        create_type_links(&conn).expect("create");
        create_type_links(&conn).expect("create again");
        conn.close().expect("close");
        let reader = crate::conn::open_read_only(&path).expect("read-only reopen");
        assert!(has_type_links(&reader));
    }

    #[test]
    fn type_link_rows_go_with_the_rows_they_reference() {
        let (_path_dir, path) = temp_db("type-links-cascade");
        let conn = open_initialized(&path).expect("open");
        create_type_links(&conn).expect("create");
        conn.execute_batch(
            "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) VALUES ('f', 'r', 'a.ts', 'typescript');
             INSERT INTO symbols (id, file_id, name, kind) VALUES
                 ('caller', 'f', 'create', 'method'), ('target', 'f', 'save', 'method'),
                 ('type', 'f', 'Repo', 'interface'), ('impl', 'f', 'PgRepo', 'class');
             INSERT INTO edges (id, source_id, target_name, kind) VALUES ('e', 'caller', 'save', 'calls');
             INSERT INTO type_facts VALUES
                 ('receiver', 'caller', 'e', 3, 4, 'save', 'Repo', NULL, 0, 0);
             INSERT INTO routes VALUES ('caller', 'POST', '/items', 2);
             INSERT INTO inferred_links VALUES ('caller', 3, 4, 'save', 'target', 'type', 'impl');",
        )
        .expect("rows");
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect("count") };

        conn.execute("DELETE FROM edges WHERE id = 'e'", [])
            .expect("delete edge");
        assert_eq!(
            count("SELECT COUNT(*) FROM type_facts WHERE edge_id IS NULL"),
            1,
            "a fact outlives its edge"
        );

        for (symbol, facts_and_routes_left) in
            [("target", 2), ("type", 2), ("impl", 2), ("caller", 0)]
        {
            conn.execute_batch("BEGIN").expect("begin");
            conn.execute("DELETE FROM symbols WHERE id = ?", [symbol])
                .expect("delete symbol");
            assert_eq!(
                count("SELECT COUNT(*) FROM inferred_links"),
                0,
                "link after deleting {symbol}"
            );
            assert_eq!(
                count("SELECT (SELECT COUNT(*) FROM type_facts) + (SELECT COUNT(*) FROM routes)"),
                facts_and_routes_left,
                "facts and routes after deleting {symbol}"
            );
            conn.execute_batch("ROLLBACK").expect("rollback");
        }
    }

    #[test]
    fn deleting_a_symbol_finds_its_imports_by_index_also_in_an_existing_store() {
        let (_path_dir, path) = temp_db("imports-index");
        let conn = open_initialized(&path).expect("open");
        conn.execute_batch("DROP INDEX IF EXISTS idx_imports_resolved")
            .expect("store without the index");
        conn.close().expect("close");
        let plan = |conn: &Connection, sql: &str| -> String {
            conn.prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .expect("prepare")
                .query_map([], |r| r.get::<_, String>("detail"))
                .expect("query")
                .collect::<rusqlite::Result<Vec<_>>>()
                .expect("plan")
                .join("; ")
        };
        const DELETE: &str = "DELETE FROM symbols WHERE file_id = 'f'";
        const DETACH: &str = "UPDATE imports SET resolved_symbol_id = NULL
            WHERE resolved_symbol_id IN (SELECT id FROM symbols WHERE file_id = 'f')";

        let reader = crate::conn::open_read_only(&path).expect("read-only open");
        assert!(plan(&reader, DETACH).contains("SCAN imports"));
        reader.close().expect("close reader");

        let conn = open_existing(&path).expect("writable open");
        for sql in [DELETE, DETACH] {
            let plan = plan(&conn, sql);
            assert!(!plan.contains("SCAN imports"), "{sql}: {plan}");
            assert!(plan.contains("idx_imports_resolved"), "{sql}: {plan}");
        }
    }

    #[test]
    fn an_older_store_loses_the_retired_tables_and_their_marker() {
        let (_path_dir, path) = temp_db("retired");
        Connection::open(&path)
            .expect("create")
            .execute_batch(&format!(
                "{SCHEMA_SQL}
                 CREATE TABLE communities (id INTEGER PRIMARY KEY, label TEXT, size INTEGER);
                 CREATE TABLE symbol_communities (community_id INTEGER, symbol_id TEXT, structural_degree INTEGER);
                 CREATE TABLE agent_symbols (agent_id TEXT, symbol TEXT, memory_id TEXT, kind TEXT, ts TEXT);
                 CREATE TABLE closure_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE INDEX idx_agent_symbols_symbol_ts ON agent_symbols(symbol, ts);
                 INSERT INTO communities VALUES (1, 'core', 2);
                 INSERT INTO closure_state (key, value) VALUES ('communities_stale', '1'), ('dataflow_stale', '1');"
            ))
            .expect("old store");
        let conn = open_initialized(&path).expect("migrate");
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect("count") };
        assert_eq!(
            count(
                "SELECT COUNT(*) FROM sqlite_master WHERE name IN \
                 ('communities', 'symbol_communities', 'agent_symbols', 'idx_agent_symbols_symbol_ts')"
            ),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM closure_state WHERE key = 'communities_stale'"),
            0
        );
        assert_eq!(
            count("SELECT COUNT(*) FROM closure_state WHERE key = 'dataflow_stale'"),
            1,
            "other markers stay"
        );
        conn.close().expect("close");
    }

    #[test]
    fn fresh_store_column_order_matches_the_migrated_layout() {
        let (_path_dir, path) = temp_db("columns");
        let conn = open_initialized(&path).expect("open writable");
        let cols = |table: &str| -> Vec<String> {
            let mut stmt = conn
                .prepare(&format!("PRAGMA table_info({table})"))
                .expect("table_info");
            let rows = stmt.query_map([], |r| r.get::<_, String>(1)).expect("cols");
            rows.map(|c| c.expect("col")).collect()
        };
        assert_eq!(
            cols("edges"),
            vec![
                "id",
                "source_id",
                "target_id",
                "target_name",
                "kind",
                "line",
                "column",
                "resolution",
                "source",
                "ref_name",
                "receiver_type",
                "call_arity",
                "resolution_basis",
            ]
        );
        assert_eq!(
            cols("symbols"),
            vec![
                "id",
                "file_id",
                "name",
                "qualified_name",
                "kind",
                "line_start",
                "line_end",
                "column_start",
                "column_end",
                "docstring",
                "modifiers",
                "metadata",
                "parameters",
                "return_type",
                "parent_scope",
                "imports_summary",
                "body",
                "source",
                "arity",
            ]
        );
        assert_eq!(
            cols("files"),
            vec![
                "id",
                "repo_id",
                "path",
                "language",
                "hash",
                "line_count",
                "indexed_at",
                "size",
                "mtime",
            ]
        );
        assert_eq!(
            cols("imports"),
            vec![
                "id",
                "file_id",
                "imported_path",
                "resolved_symbol_id",
                "line",
                "local_alias"
            ]
        );
        conn.close().expect("close");

        // The store matches the expected content-table set (the live parity
        // check lives in the G2 gate script).
        let conn = crate::conn::open_read_only(&path).expect("read-only reopen");
        let classes = crate::dump::classify_tables(&conn).expect("classify");
        let content: Vec<&String> = classes
            .iter()
            .filter(|(_, c)| **c == crate::dump::TableClass::Content)
            .map(|(n, _)| n)
            .collect();
        for expected in [
            "repos",
            "files",
            "symbols",
            "edges",
            "imports",
            "parse_errors",
            "skipped_files",
            "rationale",
            "schema_meta",
            "build_runs",
            "dataflow",
        ] {
            assert!(
                content.iter().any(|n| n.as_str() == expected),
                "missing {expected}"
            );
        }
        let _ = fs::remove_file(&path);
        let _ = fs::remove_dir(path.parent().expect("parent"));
    }

    #[test]
    fn apply_schema_sets_user_version_to_migration_count() {
        let (_path_dir, path) = temp_db("user-version");
        let conn = open_initialized(&path).expect("open initialized");
        let version: i64 = conn
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("user_version");
        assert_eq!(version, MIGRATIONS.len() as i64);
        conn.close().expect("close");
    }

    #[test]
    fn reopening_an_up_to_date_store_commits_nothing() {
        let (_path_dir, path) = temp_db("reopen");
        open_initialized(&path)
            .expect("first open")
            .close()
            .expect("close first");
        let watcher = crate::conn::open_read_only(&path).expect("watcher");
        let data_version = |conn: &Connection| -> i64 {
            conn.query_row("PRAGMA data_version", [], |r| r.get(0))
                .expect("data_version")
        };
        let before = data_version(&watcher);
        let reopened = open_existing(&path).expect("second open");
        let version: i64 = reopened
            .query_row("PRAGMA user_version", [], |r| r.get(0))
            .expect("user_version");
        reopened.close().expect("close second");
        assert_eq!(version, MIGRATIONS.len() as i64);
        assert_eq!(
            data_version(&watcher),
            before,
            "a writable open of an up-to-date store must not commit anything"
        );
        watcher.close().expect("close watcher");
    }

    /// A store carrying the narrow `transitive_edges` primary key and one row.
    fn narrow_key_store(tag: &str) -> (tempfile::TempDir, std::path::PathBuf) {
        let (dir, path) = temp_db(tag);
        Connection::open(&path)
            .expect("open raw")
            .execute_batch(
                "CREATE TABLE schema_meta (key TEXT PRIMARY KEY, value TEXT);
                 CREATE TABLE closure_state (key TEXT PRIMARY KEY, value TEXT NOT NULL);
                 CREATE TABLE transitive_edges (
                     source_id TEXT NOT NULL,
                     target_name TEXT NOT NULL,
                     target_id TEXT,
                     distance INTEGER NOT NULL,
                     PRIMARY KEY (source_id, target_name, distance)
                 );
                 INSERT INTO closure_state VALUES ('stale', '0');
                 INSERT INTO transitive_edges VALUES ('s1', 'parse', 'p1', 1);",
            )
            .expect("seed old store");
        (dir, path)
    }

    /// Sorted names of the `idx_transitive_*` indexes the open store carries.
    fn transitive_indexes(conn: &Connection) -> Vec<String> {
        let mut stmt = conn
            .prepare(
                "SELECT name FROM sqlite_master
                 WHERE type = 'index' AND name LIKE 'idx_transitive_%' ORDER BY name",
            )
            .expect("prepare");
        let rows = stmt
            .query_map([], |r| r.get::<_, String>(0))
            .expect("query");
        rows.map(|name| name.expect("index name")).collect()
    }

    #[test]
    fn transitive_indexes_exist_after_a_fresh_open_and_after_the_key_migration() {
        let mut expected: Vec<String> = SCHEMA_SQL
            .split_whitespace()
            .filter(|token| token.starts_with("idx_transitive_"))
            .map(str::to_string)
            .collect();
        expected.push("idx_transitive_target_id".to_string());
        expected.sort();

        let (_fresh_dir, fresh) = temp_db("te-indexes-fresh");
        let conn = open_initialized(&fresh).expect("open fresh");
        assert_eq!(transitive_indexes(&conn), expected, "fresh store");
        conn.close().expect("close fresh");

        let (_old_dir, old) = narrow_key_store("te-indexes-upgrade");
        let upgraded = open_existing(&old).expect("upgrade old store");
        assert_eq!(transitive_indexes(&upgraded), expected, "migrated store");
        upgraded.close().expect("close upgraded");
    }

    #[test]
    fn transitive_edges_key_keeps_distinct_targets_sharing_a_name() {
        let (_fresh_dir, fresh) = temp_db("te-fresh");
        let conn = open_initialized(&fresh).expect("open fresh");
        conn.execute(
            "INSERT OR IGNORE INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s1', 'parse', 'p1', 1)",
            [],
        )
        .expect("insert p1");
        conn.execute(
            "INSERT OR IGNORE INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s1', 'parse', 'p2', 1)",
            [],
        )
        .expect("insert p2");
        // An exact duplicate of a stored row still collapses under INSERT OR IGNORE.
        conn.execute(
            "INSERT OR IGNORE INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s1', 'parse', 'p2', 1)",
            [],
        )
        .expect("dup p2");
        conn.execute(
            "INSERT OR IGNORE INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('s1', 'ext', NULL, 1)",
            [],
        )
        .expect("insert unresolved target");
        let count: i64 = conn
            .query_row("SELECT COUNT(*) FROM transitive_edges", [], |r| r.get(0))
            .expect("count");
        assert_eq!(count, 3);
        conn.close().expect("close fresh");

        // An older store built with the narrow primary key upgrades in place.
        let (_old_dir, old) = narrow_key_store("te-upgrade");
        let upgraded = open_existing(&old).expect("upgrade old store");
        upgraded
            .execute(
                "INSERT OR IGNORE INTO transitive_edges (source_id, target_name, target_id, distance) \
                 VALUES ('s1', 'parse', 'p2', 1)",
                [],
            )
            .expect("insert p2 after upgrade");
        let count: i64 = upgraded
            .query_row("SELECT COUNT(*) FROM transitive_edges", [], |r| r.get(0))
            .expect("count upgraded");
        assert_eq!(count, 2);
        let stale: String = upgraded
            .query_row(
                "SELECT value FROM closure_state WHERE key = 'stale'",
                [],
                |r| r.get(0),
            )
            .expect("stale");
        assert_eq!(stale, "1");
        upgraded.close().expect("close upgraded");
    }
}
