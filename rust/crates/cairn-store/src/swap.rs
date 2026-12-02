//! Store replacement: advisory build lock, WAL-safe atomic swap, telemetry and
//! store-state carry-over.

use std::cell::Cell;
use std::fs::{File, OpenOptions, TryLockError};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use rusqlite::Connection;

/// Durable analytics carried across a swap; operational tables are rebuilt.
const TELEMETRY_TABLE_COLUMNS: &[(&str, &str)] = &[
    (
        "build_runs",
        "kind, started_at, duration_s, phase_timings, repos, files, symbols, \
         edges, resolution_exact, resolution_ambiguous, resolution_unresolved, \
         parse_errors, skipped, workers, session_id",
    ),
    ("events", "ts, name, session_id, attrs"),
    (
        "tool_metrics",
        "tool_name, session_id, invoked_at, duration_ms, status, error_message, \
         req_chars, resp_chars, args_summary, source, \
         truncated_from_chars, truncated_to_chars",
    ),
];

/// User-authored rows and bookkeeping carried row for row across a swap,
/// parents before children.
const STATE_TABLE_COLUMNS: &[(&str, &str)] = &[
    (
        "memory_validity",
        "concept_id, valid_from, valid_until, successor_symbol",
    ),
    (
        "memory_refs",
        "id, memory_path, session_id, referenced_at, context",
    ),
    (
        "memory_failure_signatures",
        "sig, tool_name, occurrences, first_seen, last_seen",
    ),
    ("agent_symbols", "agent_id, symbol, memory_id, kind, ts"),
    ("knowledge_doc_refs", "doc_id, ref, ref_kind, verified"),
    (
        "knowledge_edges",
        "doc_id, related_id, relation, kind, provenance, created_at",
    ),
    (
        "knowledge_embeddings",
        "doc_id, chunk_index, model, dim, vec, chunk, embedded_at",
    ),
    (
        "dataflow",
        "symbol, repo, within_repo, cross_repo, analysis_errors, updated",
    ),
];

/// `closure_state` row marking the carried `dataflow` index as stale.
const DATAFLOW_STALE: (&str, &str) = ("dataflow_stale", "1");

/// Symbol-id keyed indexes a full build cannot carry, each with the command
/// that rebuilds it.
const DROPPED_INDEXES: &[(&str, &[&str])] = &[
    ("cairn build --with-closure", &["transitive_edges"]),
    ("cairn communities", &["communities", "symbol_communities"]),
];

/// Longest a swap waits for the live store's checkpoint to stop reporting busy,
/// and the pause between two attempts.
const CHECKPOINT_WAIT: Duration = Duration::from_secs(10);
const CHECKPOINT_POLL: Duration = Duration::from_millis(50);

/// Pause between two attempts on a waited flock.
const LOCK_POLL: Duration = Duration::from_millis(20);

/// Held exclusive flock on a lock file; released on drop.
pub struct BuildLock(File);

impl Drop for BuildLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut raw = path.as_os_str().to_owned();
    raw.push(suffix);
    PathBuf::from(raw)
}

/// The staging path `<db>.tmp` a full build is written to before the swap.
pub fn staging_path(db: &Path) -> PathBuf {
    with_suffix(db, ".tmp")
}

/// Acquire the non-blocking advisory writer lock for `db`; Err on contention.
pub fn build_lock(db: &Path) -> Result<BuildLock, String> {
    if let Some(parent) = db.parent().filter(|p| !p.as_os_str().is_empty()) {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let file = open_lock_file(&with_suffix(db, ".build.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(BuildLock(file)),
        Err(TryLockError::WouldBlock) => Err(format!(
            "Cannot acquire build lock: another build or update is already in \
             progress on {}. Wait for it to finish and retry.",
            db.display()
        )),
        Err(TryLockError::Error(e)) => Err(e.to_string()),
    }
}

/// Create-or-open the lock file at `path`.
fn open_lock_file(path: &Path) -> Result<File, String> {
    OpenOptions::new()
        .create(true)
        .truncate(false)
        .write(true)
        .open(path)
        .map_err(|e| format!("{}: {e}", path.display()))
}

/// Acquire the exclusive flock at `path` (the file is created when absent),
/// waiting up to `wait` for another holder; Err on timeout.
pub fn lock_file(path: &Path, wait: Duration) -> Result<BuildLock, String> {
    let file = open_lock_file(path)?;
    let deadline = Instant::now() + wait;
    loop {
        match file.try_lock() {
            Ok(()) => return Ok(BuildLock(file)),
            Err(TryLockError::Error(e)) => return Err(format!("{}: {e}", path.display())),
            Err(TryLockError::WouldBlock) if Instant::now() >= deadline => {
                return Err(format!(
                    "timed out after {}ms waiting for the lock on {}",
                    wait.as_millis(),
                    path.display()
                ));
            }
            Err(TryLockError::WouldBlock) => std::thread::sleep(LOCK_POLL),
        }
    }
}

/// Unlink `<db>-wal` and `<db>-shm` if present.
pub fn remove_sidecars(db: &Path) {
    for suffix in ["-wal", "-shm"] {
        let _ = std::fs::remove_file(with_suffix(db, suffix));
    }
}

/// Store file identity: (dev, inode) on Unix; (len, mtime_ns) elsewhere.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct StoreId(u64, u64);

/// The identity of the store file at `path`; None when it cannot be read.
pub fn store_id(path: &Path) -> Option<StoreId> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let meta = std::fs::metadata(path).ok()?;
        Some(StoreId(meta.dev(), meta.ino()))
    }
    #[cfg(not(unix))]
    {
        use std::time::UNIX_EPOCH;
        let meta = std::fs::metadata(path).ok()?;
        let mtime = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(StoreId(meta.len(), mtime.as_nanos() as u64))
    }
}

/// Acquire the build lock, then open the store: a connection opened before a
/// full build's swap keeps writing to the replaced (unlinked) file.
pub fn open_locked(db: &Path) -> Result<(BuildLock, Connection), String> {
    let lock = build_lock(db)?;
    let conn = crate::schema::open_initialized(db)
        .map_err(|e| format!("open store {}: {e}", db.display()))?;
    Ok((lock, conn))
}

/// Pinned store identity for a write session that re-takes the build lock per
/// write and aborts when a concurrent build replaced the store file.
pub struct StorePin {
    db: PathBuf,
    id: Cell<Option<StoreId>>,
}

/// The build lock held for one write against a pinned store.
pub struct PinnedLock<'a> {
    pin: &'a StorePin,
    _lock: BuildLock,
}

impl Drop for PinnedLock<'_> {
    fn drop(&mut self) {
        // Absorb this session's own writes so only a replacement trips the pin.
        self.pin.id.set(store_id(&self.pin.db));
    }
}

impl StorePin {
    /// Open `db` under the build lock and pin its identity; the lock is released.
    pub fn open(db: &Path) -> Result<(Connection, StorePin), String> {
        let (_lock, conn) = open_locked(db)?;
        Ok((
            conn,
            StorePin {
                db: db.to_path_buf(),
                id: Cell::new(store_id(db)),
            },
        ))
    }

    /// Re-acquire the build lock for one write; Err on contention or when the
    /// pinned store file was replaced by a concurrent build.
    pub fn write_lock(&self) -> Result<PinnedLock<'_>, String> {
        let lock = build_lock(&self.db)?;
        if store_id(&self.db) != self.id.get() {
            return Err(format!(
                "store replaced by a concurrent build on {}: re-run the command",
                self.db.display()
            ));
        }
        Ok(PinnedLock {
            pin: self,
            _lock: lock,
        })
    }
}

/// Remove a store file and its sidecars (missing is fine).
pub fn discard(db: &Path) {
    remove_sidecars(db);
    let _ = std::fs::remove_file(db);
}

/// Atomically replace the WAL-mode store at `db` with `staged`; Err while the
/// live store's checkpoint stays busy.
pub fn swap_db_file(staged: &Path, db: &Path) -> Result<(), String> {
    swap_db_file_waiting(staged, db, CHECKPOINT_WAIT)
}

/// `swap_db_file` giving a busy checkpoint up to `wait` to clear; a missing
/// `staged` file is refused before the live store is touched.
fn swap_db_file_waiting(staged: &Path, db: &Path, wait: Duration) -> Result<(), String> {
    if !staged.exists() {
        return Err(format!(
            "swap {}: staged store {} is missing",
            db.display(),
            staged.display()
        ));
    }
    if db.exists() {
        checkpoint_for_swap(db, wait)?;
    }
    remove_sidecars(db);
    rename_staged(staged, db)?;
    remove_sidecars(staged);
    Ok(())
}

/// Run `wal_checkpoint(TRUNCATE)` on `db`, re-trying while it reports busy
/// until `wait` elapses; Err when it never clears.
fn checkpoint_for_swap(db: &Path, wait: Duration) -> Result<(), String> {
    let conn = Connection::open(db).map_err(|e| format!("checkpoint {}: {e}", db.display()))?;
    conn.busy_timeout(wait)
        .map_err(|e| format!("checkpoint {}: {e}", db.display()))?;
    let deadline = Instant::now() + wait;
    loop {
        match checkpoint(&conn) {
            Checkpoint::Cleared | Checkpoint::Unreadable => return Ok(()),
            Checkpoint::Busy if Instant::now() >= deadline => {
                return Err(format!(
                    "cannot swap over {}: its checkpoint stayed busy for {}ms; let the \
                     readers and writers on it finish and retry",
                    db.display(),
                    wait.as_millis()
                ));
            }
            Checkpoint::Busy => std::thread::sleep(CHECKPOINT_POLL),
        }
    }
}

/// Outcome of one `wal_checkpoint(TRUNCATE)` attempt.
enum Checkpoint {
    Cleared,
    Busy,
    /// The statement failed for a reason other than busy; nothing is
    /// checkpointed and the swap proceeds.
    Unreadable,
}

fn checkpoint(conn: &Connection) -> Checkpoint {
    match conn.query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |r| {
        r.get::<_, i64>(0)
    }) {
        Ok(0) => Checkpoint::Cleared,
        Ok(_) => Checkpoint::Busy,
        Err(rusqlite::Error::SqliteFailure(e, _))
            if e.code == rusqlite::ErrorCode::DatabaseBusy =>
        {
            Checkpoint::Busy
        }
        Err(_) => Checkpoint::Unreadable,
    }
}

/// Rename the staged store onto the live name; on Windows, where a handle
/// without share-delete denies that rename, copy the staged file over the live
/// one instead and let readers detect the swap by identity.
fn rename_staged(staged: &Path, db: &Path) -> Result<(), String> {
    let renamed = std::fs::rename(staged, db);
    #[cfg(not(windows))]
    {
        renamed.map_err(|e| format!("swap {}: {e}", db.display()))
    }
    #[cfg(windows)]
    {
        if renamed.is_err() {
            std::fs::copy(staged, db).map_err(|e| format!("swap {}: {e}", db.display()))?;
            let _ = std::fs::remove_file(staged);
        }
        Ok(())
    }
}

/// Attach `old_db` as `srcdb` on `dest` for `body`; None when `old_db` is
/// absent or cannot be attached.
fn with_source<T>(dest: &Connection, old_db: &Path, body: impl FnOnce() -> T) -> Option<T> {
    if !old_db.exists() {
        return None;
    }
    dest.execute(
        "ATTACH DATABASE ? AS srcdb",
        [old_db.to_string_lossy().as_ref()],
    )
    .ok()?;
    let value = body();
    let _ = dest.execute("DETACH DATABASE srcdb", []);
    Some(value)
}

/// Rows `schema` (`main` or `srcdb`) holds in `table`; None when it has no such table.
fn table_rows(conn: &Connection, schema: &str, table: &str) -> Option<i64> {
    let present = conn
        .query_row(
            &format!("SELECT 1 FROM {schema}.sqlite_master WHERE type = 'table' AND name = ?"),
            [table],
            |_| Ok(()),
        )
        .is_ok();
    present.then(|| {
        conn.query_row(&format!("SELECT COUNT(*) FROM {schema}.{table}"), [], |r| {
            r.get(0)
        })
        .unwrap_or(0)
    })
}

/// Best-effort append of retained analytics history from `old_db` into `dest`.
pub fn copy_telemetry_tables(dest: &Connection, old_db: &Path) {
    with_source(dest, old_db, || {
        for (table, columns) in TELEMETRY_TABLE_COLUMNS {
            if table_rows(dest, "srcdb", table).is_some() {
                let _ = dest.execute(
                    &format!(
                        "INSERT INTO {table} ({columns}) SELECT {columns} FROM srcdb.{table} ORDER BY id"
                    ),
                    [],
                );
            }
        }
    });
}

/// Carry user-authored rows and bookkeeping from `old_db` into `dest` in one
/// transaction, marking carried `dataflow` rows stale; returns `(table, rows)`
/// of the symbol-id keyed indexes the old store held and `dest` does not.
fn carry_store_state(dest: &Connection, old_db: &Path) -> Vec<(&'static str, i64)> {
    let dropped = with_source(dest, old_db, || {
        if let Err(e) = carry_state(dest) {
            let tables = STATE_TABLE_COLUMNS
                .iter()
                .map(|(table, _)| *table)
                .collect::<Vec<_>>()
                .join(", ");
            eprintln!("cairn: store state carry-over failed: {e}; none of {tables} were carried");
        }
        DROPPED_INDEXES
            .iter()
            .flat_map(|(_, tables)| tables.iter())
            .filter_map(|table| {
                let held = table_rows(dest, "srcdb", table).filter(|rows| *rows > 0)?;
                (table_rows(dest, "main", table).unwrap_or(0) == 0).then_some((*table, held))
            })
            .collect::<Vec<(&'static str, i64)>>()
    })
    .unwrap_or_default();
    let notice = dropped_notice(&dropped);
    if !notice.is_empty() {
        eprintln!("{notice}");
    }
    dropped
}

/// The state carries and the stale marker as one transaction: all of them or none.
fn carry_state(dest: &Connection) -> rusqlite::Result<()> {
    let tx = dest.unchecked_transaction()?;
    let mut dataflow_rows = 0;
    for &(table, columns) in STATE_TABLE_COLUMNS {
        if table_rows(dest, "srcdb", table).is_none() {
            continue;
        }
        let rows = tx.execute(
            &format!("INSERT INTO main.{table} ({columns}) SELECT {columns} FROM srcdb.{table}"),
            [],
        )?;
        if table == "dataflow" {
            dataflow_rows = rows;
        }
    }
    if dataflow_rows > 0 {
        tx.execute(
            "INSERT OR REPLACE INTO main.closure_state (key, value) VALUES (?1, ?2)",
            [DATAFLOW_STALE.0, DATAFLOW_STALE.1],
        )?;
    }
    tx.commit()
}

/// The stderr line naming the symbol-id keyed indexes a full build leaves
/// behind and the command that rebuilds each; empty when there are none.
fn dropped_notice(dropped: &[(&str, i64)]) -> String {
    if dropped.is_empty() {
        return String::new();
    }
    let groups: Vec<String> = DROPPED_INDEXES
        .iter()
        .filter_map(|(command, tables)| {
            let names: Vec<String> = tables
                .iter()
                .filter_map(|table| {
                    dropped
                        .iter()
                        .find(|(name, _)| name == table)
                        .map(|(_, rows)| {
                            format!(
                                "{table} ({rows} {})",
                                if *rows == 1 { "row" } else { "rows" }
                            )
                        })
                })
                .collect();
            (!names.is_empty()).then(|| format!("{}; rebuild with `{command}`", names.join(", ")))
        })
        .collect();
    format!(
        "cairn: the full build replaced the symbol ids, so these indexes were not carried: {}",
        groups.join(". ")
    )
}

/// A relative build's ids (empty root, `/`-prefixed nested) re-key onto the scanned root id.
const SAME_FILE: &str = "JOIN main.files nf ON nf.path = of2.path AND nf.hash = of2.hash \
     AND (nf.repo_id = of2.repo_id \
          OR (of2.repo_id = '' OR of2.repo_id GLOB '/*') \
             AND nf.repo_id = (SELECT id FROM main.repos WHERE path = '.' AND id <> '' LIMIT 1) \
                 || of2.repo_id)";

/// The identity a stored vector is matched by, between symbols `new` and `old`.
fn same_identity(new: &str, old: &str) -> String {
    format!(
        "{new}.qualified_name IS {old}.qualified_name AND {new}.name = {old}.name \
         AND {new}.kind = {old}.kind AND {new}.line_start = {old}.line_start"
    )
}

/// Per-file lookup: left to itself the planner walks every symbol of the same
/// kind for each vector. Symbols sharing an identity pair by span, or carry
/// when that identity is unique on both sides.
fn same_symbol() -> String {
    let span = "ns.line_end IS os.line_end AND ns.column_start IS os.column_start \
                AND ns.column_end IS os.column_end";
    let unique = format!(
        "(SELECT COUNT(*) FROM srcdb.symbols y WHERE y.file_id = os.file_id AND {}) = 1 \
         AND (SELECT COUNT(*) FROM main.symbols x WHERE x.file_id = ns.file_id AND {}) = 1",
        same_identity("y", "os"),
        same_identity("x", "os")
    );
    format!(
        "JOIN main.symbols ns INDEXED BY idx_symbols_file ON ns.file_id = nf.id \
         AND {} AND ({span} OR {unique})",
        same_identity("ns", "os")
    )
}

/// The memory-embedding carry statement.
const MEMORY_EMBEDDINGS_CARRY: &str = "INSERT INTO main.memory_embeddings \
     (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
     SELECT doc_id, chunk_index, model, dim, vec, chunk, embedded_at FROM srcdb.memory_embeddings";

/// The base and multi-vector carry statements.
fn carry_vector_statements() -> [String; 2] {
    let same_symbol = same_symbol();
    [
        // Base vectors: match per unchanged file (hash equal), pairing
        // same-named symbols by qualified name (NULL-safe) and line.
        format!(
            "INSERT OR IGNORE INTO main.embeddings \
             (symbol_id, model, dim, vec, chunk, embedded_at, content_hash) \
             SELECT DISTINCT ns.id, o.model, o.dim, o.vec, o.chunk, o.embedded_at, o.content_hash \
             FROM srcdb.embeddings o \
             JOIN srcdb.symbols os ON os.id = o.symbol_id \
             JOIN srcdb.files of2 ON of2.id = os.file_id {SAME_FILE} {same_symbol}"
        ),
        format!(
            "INSERT OR IGNORE INTO main.embeddings_mv \
             (symbol_id, model, vector_kind, dim, vec, chunk, content_hash, embedded_at) \
             SELECT DISTINCT ns.id, o.model, o.vector_kind, o.dim, o.vec, o.chunk, \
             o.content_hash, o.embedded_at \
             FROM srcdb.embeddings_mv o \
             JOIN srcdb.symbols os ON os.id = o.symbol_id \
             JOIN srcdb.files of2 ON of2.id = os.file_id {SAME_FILE} {same_symbol}"
        ),
    ]
}

/// Run the vector carries as one transaction: both tables are carried or neither.
fn carry_vectors(dest: &Connection, statements: [String; 2]) -> rusqlite::Result<()> {
    let tx = dest.unchecked_transaction()?;
    for sql in statements {
        tx.execute(&sql, [])?;
    }
    tx.commit()
}

/// Carry embeddings `db` -> `staged` by stable identity (repo, path, file
/// hash, qualified name, line, model), remapping symbol ids; symbols sharing
/// an identity pair by span. Memory embeddings carry; vec0 mirrors rebuild on embed.
pub fn carry_embeddings(dest: &Connection, old_db: &Path) {
    let Some((fitted, available, carried)) = with_source(dest, old_db, || {
        let count = |sql: &str| -> i64 { dest.query_row(sql, [], |r| r.get(0)).unwrap_or(0) };
        let available = count("SELECT COUNT(*) FROM srcdb.embeddings");
        let vectors = carry_vectors(dest, carry_vector_statements());
        if let Err(e) = &vectors {
            eprintln!("cairn: embedding carry-over failed: {e}; run `cairn embed`");
        }
        if let Err(e) = dest.execute(MEMORY_EMBEDDINGS_CARRY, []) {
            eprintln!("cairn: memory embedding carry-over failed: {e}");
        }
        (
            vectors.is_ok(),
            available,
            count("SELECT COUNT(*) FROM main.embeddings"),
        )
    }) else {
        return;
    };
    if fitted && available > 0 && carried == 0 {
        eprintln!(
            "cairn: none of the {available} stored embeddings fit the rebuilt store; run `cairn embed`"
        );
    }
}

/// Carry telemetry, store state and embeddings from `db` into `staged`, then
/// swap `staged` over `db`; the caller holds the build lock.
pub fn install_staged(staged: &Path, db: &Path) -> Result<(), String> {
    {
        let conn = Connection::open(staged).map_err(|e| e.to_string())?;
        copy_telemetry_tables(&conn, db);
        carry_store_state(&conn, db);
        carry_embeddings(&conn, db);
    }
    swap_db_file(staged, db)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn build_lock_is_exclusive_until_dropped() {
        let dir = std::env::temp_dir().join(format!("cairn-swap-lock-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let db = dir.join("store.kg");
        let held = build_lock(&db).expect("first lock");
        let err = build_lock(&db).err().expect("contended lock must fail");
        assert!(err.contains("Cannot acquire build lock"), "{err}");
        drop(held);
        build_lock(&db).expect("lock after release");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One file whose two symbols share an identity, filed under the last of
    /// `repos` `(id, path)` rows; `embedded` gives each a base vector and two
    /// multi-vectors.
    fn store_with_shared_identity(path: &Path, repos: &[(&str, &str)], embedded: bool) {
        let conn = crate::schema::open_initialized(path).expect("store");
        for (id, repo_path) in repos {
            conn.execute(
                "INSERT INTO repos (id, name, path) VALUES (?1, ?1, ?2)",
                [*id, *repo_path],
            )
            .expect("repo");
        }
        conn.execute(
            "INSERT INTO files (id, repo_id, path, language, hash) \
             VALUES ('f', ?1, 'a.js', 'javascript', 'h')",
            [repos[repos.len() - 1].0],
        )
        .expect("file");
        for id in ["s1", "s2"] {
            conn.execute(
                "INSERT INTO symbols (id, file_id, name, kind, line_start) \
                 VALUES (?1, 'f', 'n', 'function', 1)",
                [id],
            )
            .expect("symbol");
            if !embedded {
                continue;
            }
            conn.execute(
                "INSERT INTO embeddings (symbol_id, model, dim, vec, chunk) \
                 VALUES (?1, 'm', 2, x'0000803f0000003f', 'n')",
                [id],
            )
            .expect("embedding");
            for part in ["a", "b"] {
                conn.execute(
                    "INSERT INTO embeddings_mv (symbol_id, model, vector_kind, dim, vec, chunk) \
                     VALUES (?1, 'm', ?2, 2, x'0000803f0000003f', ?2)",
                    rusqlite::params![id, part],
                )
                .expect("multi-vector");
            }
        }
    }

    /// `(symbols with a base vector, multi-vectors)` the store holds.
    fn vector_counts(conn: &Connection) -> (i64, i64) {
        let count = |sql: &str| -> i64 { conn.query_row(sql, [], |r| r.get(0)).expect("count") };
        (
            count("SELECT COUNT(DISTINCT symbol_id) FROM embeddings"),
            count("SELECT COUNT(*) FROM embeddings_mv"),
        )
    }

    /// `read` over a fresh store under `new_repos` after a carry-over from an
    /// embedded store filed under `old_repo`; `tune` sees `(old, new)` before the carry.
    fn after_carry<T>(
        old_repo: &str,
        new_repos: &[(&str, &str)],
        tune: impl FnOnce(&Connection, &Connection),
        read: impl FnOnce(&Connection) -> T,
    ) -> T {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cairn-swap-carry-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (old, new) = (dir.join("old.kg"), dir.join("new.kg"));
        let _ = std::fs::remove_file(&old);
        let _ = std::fs::remove_file(&new);
        store_with_shared_identity(&old, &[(old_repo, ".")], true);
        store_with_shared_identity(&new, new_repos, false);
        let new_conn = Connection::open(&new).expect("open");
        tune(&Connection::open(&old).expect("open"), &new_conn);

        carry_embeddings(&new_conn, &old);

        let value = read(&new_conn);
        let _ = std::fs::remove_dir_all(&dir);
        value
    }

    /// `(symbols with a base vector, multi-vectors)` the new store holds after
    /// a carry-over from a store filed under `old_repo`.
    fn carried(old_repo: &str, new_repos: &[(&str, &str)]) -> (i64, i64) {
        after_carry(old_repo, new_repos, |_, _| {}, vector_counts)
    }

    #[test]
    fn carry_embeddings_survives_shared_identities_and_rekeys_relative_build_ids() {
        let root = [("repo", ".")];
        let nested = [("repo", "."), ("repo/vendored", "vendored")];
        // One repo id on both sides, then the ids a relative build gave the
        // root repository and one nested under it.
        for (old_repo, new_repos) in [
            ("repo", &root[..]),
            ("", &root[..]),
            ("/vendored", &nested[..]),
        ] {
            assert_eq!(
                carried(old_repo, new_repos),
                (2, 4),
                "old repo id {old_repo:?}"
            );
        }
    }

    #[test]
    fn carry_embeddings_pairs_symbols_that_share_an_identity_by_span() {
        // Two functions on one line, embedded from different texts: each keeps
        // the vector of the symbol at its own column.
        let columns_to_vectors = after_carry(
            "repo",
            &[("repo", ".")],
            |old, new| {
                for conn in [old, new] {
                    conn.execute_batch(
                        "UPDATE symbols SET column_start = 1 WHERE id = 's1'; \
                         UPDATE symbols SET column_start = 50 WHERE id = 's2';",
                    )
                    .expect("spans");
                }
                old.execute(
                    "UPDATE embeddings SET vec = x'0000004000000040' WHERE symbol_id = 's2'",
                    [],
                )
                .expect("vector");
            },
            |new| {
                let mut stmt = new
                    .prepare(
                        "SELECT s.column_start, e.vec FROM symbols s \
                         JOIN embeddings e ON e.symbol_id = s.id ORDER BY s.column_start",
                    )
                    .expect("prepare");
                stmt.query_map([], |r| {
                    Ok((r.get::<_, Option<i64>>(0)?, r.get::<_, Vec<u8>>(1)?))
                })
                .expect("rows")
                .map(|row| row.expect("row"))
                .collect::<Vec<_>>()
            },
        );
        assert_eq!(
            columns_to_vectors,
            [
                (
                    Some(1),
                    vec![0x00, 0x00, 0x80, 0x3f, 0x00, 0x00, 0x00, 0x3f]
                ),
                (
                    Some(50),
                    vec![0x00, 0x00, 0x00, 0x40, 0x00, 0x00, 0x00, 0x40]
                ),
            ]
        );
    }

    #[test]
    fn carry_embeddings_carries_both_vector_tables_or_neither() {
        // The multi-vector insert is refused after the base vectors were carried.
        let counts = after_carry(
            "repo",
            &[("repo", ".")],
            |_, new| {
                new.execute_batch(
                    "CREATE TRIGGER refuse_multi_vector BEFORE INSERT ON embeddings_mv \
                     BEGIN SELECT RAISE(ABORT, 'refused'); END;",
                )
                .expect("trigger");
            },
            vector_counts,
        );
        assert_eq!(counts, (0, 0));
    }

    #[test]
    fn carry_vector_statements_look_symbols_up_per_file() {
        let dir = std::env::temp_dir().join(format!("cairn-swap-plan-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (old, new) = (dir.join("old.kg"), dir.join("new.kg"));
        store_with_shared_identity(&old, &[("repo", ".")], true);
        store_with_shared_identity(&new, &[("repo", ".")], false);
        let conn = Connection::open(&new).expect("open");
        conn.execute(
            "ATTACH DATABASE ? AS srcdb",
            [old.to_string_lossy().as_ref()],
        )
        .expect("attach");

        for sql in carry_vector_statements() {
            let mut stmt = conn
                .prepare(&format!("EXPLAIN QUERY PLAN {sql}"))
                .expect("explain");
            let steps: Vec<String> = stmt
                .query_map([], |r| r.get::<_, String>(3))
                .expect("plan")
                .map(|step| step.expect("step"))
                .collect();
            let lookup = steps
                .iter()
                .find(|step| step.contains(" ns "))
                .cloned()
                .unwrap_or_default();
            assert!(
                lookup.contains("idx_symbols_file"),
                "{lookup:?} in {steps:?}"
            );
            assert!(
                !lookup.contains("idx_symbols_kind"),
                "{lookup:?} in {steps:?}"
            );
        }
        drop(conn);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A fresh directory holding `old.kg` (with store state) and `new.kg`.
    fn state_stores(tag: &str) -> (PathBuf, PathBuf, PathBuf) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cairn-swap-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (old, new) = (dir.join("old.kg"), dir.join("new.kg"));
        let old_conn = crate::schema::open_initialized(&old).expect("old store");
        seed_store_state(&old_conn);
        drop(old_conn);
        crate::schema::open_initialized(&new).expect("new store");
        (dir, old, new)
    }

    /// One row in every carried state table and every symbol-id keyed index.
    fn seed_store_state(conn: &Connection) {
        conn.execute_batch(
            "INSERT INTO memory_validity VALUES ('c1', '2020-01-01', NULL, NULL);
             INSERT INTO memory_refs (id, memory_path, session_id, referenced_at, context)
                 VALUES ('r1', 'memory/tribal/a', 's1', '2020-01-01', 'ctx');
             INSERT INTO memory_failure_signatures VALUES ('sig1', 'explore', 2, '2020-01-01', '2020-01-02');
             INSERT INTO agent_symbols VALUES ('agent-a', 'foo', NULL, 'read', '2020-01-01');
             INSERT INTO knowledge_doc_refs VALUES ('doc-1', 'src/a.rs', 'symbol', 1);
             INSERT INTO knowledge_edges VALUES ('doc-1', 'doc-2', 'related', 'wiki', NULL, 1.0);
             INSERT INTO knowledge_embeddings (doc_id, chunk_index, model, dim, vec, chunk)
                 VALUES ('doc-1', 0, 'm', 2, x'0000803f0000003f', 'text');
             INSERT INTO dataflow (symbol, repo, within_repo, cross_repo) VALUES ('foo', 'repo', '{}', '{}');
             INSERT INTO communities (id, label, size) VALUES (1, 'core', 2);
             INSERT INTO symbol_communities VALUES (1, 's1', 3);
             INSERT INTO transitive_edges (source_id, target_name, distance) VALUES ('s1', 'bar', 1);",
        )
        .expect("state rows");
    }

    /// `SELECT COUNT(*) FROM main.{table}` on `conn`.
    fn rows(conn: &Connection, table: &str) -> i64 {
        conn.query_row(&format!("SELECT COUNT(*) FROM main.{table}"), [], |r| {
            r.get(0)
        })
        .expect("count")
    }

    #[test]
    fn carry_store_state_copies_every_table_marks_dataflow_stale_and_reports_dropped_indexes() {
        let (dir, old, new) = state_stores("state");
        let dest = Connection::open(&new).expect("open");

        let dropped = carry_store_state(&dest, &old);

        for (table, _) in STATE_TABLE_COLUMNS {
            assert_eq!(rows(&dest, table), 1, "{table} must carry");
        }
        let carried: (String, String, Option<String>) = dest
            .query_row(
                "SELECT id, memory_path, context FROM memory_refs",
                [],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .expect("carried memory_refs row");
        assert_eq!(
            carried,
            ("r1".into(), "memory/tribal/a".into(), Some("ctx".into()))
        );
        let stale: String = dest
            .query_row(
                "SELECT value FROM closure_state WHERE key = 'dataflow_stale'",
                [],
                |r| r.get(0),
            )
            .expect("dataflow_stale marker");
        assert_eq!(stale, "1");
        assert_eq!(
            dropped,
            [
                ("transitive_edges", 1),
                ("communities", 1),
                ("symbol_communities", 1),
            ]
        );
        let notice = dropped_notice(&dropped);
        for expected in [
            "transitive_edges (1 row)",
            "`cairn build --with-closure`",
            "communities (1 row), symbol_communities (1 row)",
            "`cairn communities`",
        ] {
            assert!(notice.contains(expected), "{notice} must name {expected:?}");
        }
        assert_eq!(dropped_notice(&[]), "");
        assert_eq!(
            dropped_notice(&[
                ("transitive_edges", 120),
                ("communities", 1),
                ("symbol_communities", 300),
            ]),
            "cairn: the full build replaced the symbol ids, so these indexes were not carried: \
             transitive_edges (120 rows); rebuild with `cairn build --with-closure`. \
             communities (1 row), symbol_communities (300 rows); rebuild with `cairn communities`"
        );
        drop(dest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn carry_store_state_carries_every_table_or_none() {
        let (dir, old, new) = state_stores("atomic");
        let dest = Connection::open(&new).expect("open");
        // Refused after the tables ahead of it were inserted.
        dest.execute_batch(
            "CREATE TRIGGER refuse_edge BEFORE INSERT ON knowledge_edges \
             BEGIN SELECT RAISE(ABORT, 'refused'); END;",
        )
        .expect("trigger");

        carry_store_state(&dest, &old);

        for (table, _) in STATE_TABLE_COLUMNS {
            assert_eq!(rows(&dest, table), 0, "{table} must not be half carried");
        }
        assert_eq!(rows(&dest, "closure_state"), 0);
        drop(dest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn carry_store_state_skips_a_table_the_old_store_lacks_and_marks_dataflow_only_when_carried() {
        let (dir, old, new) = state_stores("older");
        let old_conn = Connection::open(&old).expect("open old");
        old_conn
            .execute_batch("DROP TABLE memory_validity; DELETE FROM dataflow;")
            .expect("older store");
        drop(old_conn);
        let dest = Connection::open(&new).expect("open");

        let dropped = carry_store_state(&dest, &old);

        assert_eq!(rows(&dest, "closure_state"), 0, "no dataflow rows carried");
        for &(table, _) in STATE_TABLE_COLUMNS {
            let expected = i64::from(table != "memory_validity" && table != "dataflow");
            assert_eq!(rows(&dest, table), expected, "{table} carry count");
        }
        assert_eq!(
            dropped,
            [
                ("transitive_edges", 1),
                ("communities", 1),
                ("symbol_communities", 1)
            ]
        );
        drop(dest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_index_the_staged_store_already_holds_is_not_reported_as_dropped() {
        let (dir, old, new) = state_stores("rebuilt");
        let dest = Connection::open(&new).expect("open");
        dest.execute(
            "INSERT INTO transitive_edges (source_id, target_name, distance) VALUES ('s1', 'bar', 1)",
            [],
        )
        .expect("closure rebuilt before the swap");

        let dropped = carry_store_state(&dest, &old);

        assert_eq!(dropped, [("communities", 1), ("symbol_communities", 1)]);
        let notice = dropped_notice(&dropped);
        assert!(notice.contains("`cairn communities`"), "{notice}");
        assert!(!notice.contains("transitive_edges"), "{notice}");
        drop(dest);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A WAL store holding one `build_runs` row, its fresh staged replacement,
    /// and a reader pinning a snapshot that predates the last commit.
    fn busy_store(tag: &str) -> (PathBuf, PathBuf, PathBuf, Connection, Connection) {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .expect("clock")
            .as_nanos();
        let dir =
            std::env::temp_dir().join(format!("cairn-swap-{tag}-{}-{nanos}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("dir");
        let (db, staged) = (dir.join("store.kg"), dir.join("store.kg.tmp"));
        {
            let conn = crate::schema::open_initialized(&db).expect("live store");
            conn.execute(
                "INSERT INTO build_runs (kind, started_at) VALUES ('build', 1.0)",
                [],
            )
            .expect("live row");
        }
        crate::schema::open_initialized(&staged).expect("staged store");
        let reader = Connection::open(&db).expect("reader");
        reader.execute_batch("BEGIN").expect("begin");
        let snapshot: i64 = reader
            .query_row("SELECT COUNT(*) FROM build_runs", [], |r| r.get(0))
            .expect("snapshot");
        assert_eq!(snapshot, 1);
        let writer = Connection::open(&db).expect("writer");
        writer
            .execute(
                "INSERT INTO build_runs (kind, started_at) VALUES ('update', 2.0)",
                [],
            )
            .expect("commit past the reader");
        (dir, db, staged, reader, writer)
    }

    #[test]
    fn swap_refuses_while_a_reader_keeps_the_live_store_busy() {
        let (dir, db, staged, reader, writer) = busy_store("busy");

        let err = swap_db_file_waiting(&staged, &db, Duration::from_millis(300))
            .expect_err("a busy store must not be swapped");

        assert!(err.contains("checkpoint stayed busy"), "{err}");
        assert!(
            staged.exists(),
            "the refused swap must keep the staged file"
        );
        let live: i64 = writer
            .query_row("SELECT COUNT(*) FROM build_runs", [], |r| r.get(0))
            .expect("live rows");
        assert_eq!(live, 2, "the live store must stand as it was");

        drop(reader);
        swap_db_file_waiting(&staged, &db, Duration::from_secs(2)).expect("swap once idle");
        drop(writer);
        assert!(!staged.exists());
        for leftover in [with_suffix(&db, "-wal"), with_suffix(&db, "-shm")] {
            assert!(!leftover.exists(), "{} must not remain", leftover.display());
        }
        let fresh = crate::conn::open_read_only(&db).expect("swapped store");
        assert_eq!(
            rows(&fresh, "build_runs"),
            0,
            "the staged store is now live"
        );
        drop(fresh);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn swap_with_a_missing_staged_file_leaves_the_live_store_as_it_is() {
        let (dir, db, _staged, reader, writer) = busy_store("missing-staged");
        drop(reader);
        let missing = dir.join("never-built.kg.tmp");
        let sizes = |file: &Path| std::fs::metadata(file).expect("file").len();
        let before: Vec<u64> = [&db, &with_suffix(&db, "-wal"), &with_suffix(&db, "-shm")]
            .iter()
            .map(|file| sizes(file))
            .collect();
        assert!(before[1] > 0, "the live WAL must hold frames");

        let err = swap_db_file_waiting(&missing, &db, Duration::from_secs(1))
            .expect_err("a missing staged file must fail the swap");

        let after: Vec<u64> = [&db, &with_suffix(&db, "-wal"), &with_suffix(&db, "-shm")]
            .iter()
            .map(|file| sizes(file))
            .collect();
        assert_eq!(after, before, "the live store and its sidecars must stand");
        assert!(!with_suffix(&db, ".replaced").exists());
        assert!(err.contains("is missing"), "{err}");
        let live: i64 = writer
            .query_row("SELECT COUNT(*) FROM build_runs", [], |r| r.get(0))
            .expect("live rows");
        assert_eq!(live, 2);
        drop(writer);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
