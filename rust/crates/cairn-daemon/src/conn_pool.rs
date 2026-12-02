//! Worker connection pool: per-flavor SQLite connections parked between tool
//! calls and reopened when the store file's identity changes (build swap).

use std::ops::Deref;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use rusqlite::Connection;

use cairn_store::swap::{StoreId, store_id};

/// Idle connections parked per flavor before extras are dropped.
const MAX_IDLE: usize = 8;

/// A parked connection and the store identity it was opened against.
struct Parked {
    id: StoreId,
    conn: Connection,
}

/// One connection flavor's idle slot.
#[derive(Default)]
struct Slot {
    idle: Mutex<Vec<Parked>>,
}

impl Slot {
    fn acquire(
        self: &Arc<Self>,
        db: &Path,
        open: impl FnOnce(&Path) -> Result<Connection, rusqlite::Error>,
    ) -> Result<ConnLease, String> {
        let current = store_id(db);
        {
            let mut idle = idle_lock(&self.idle);
            while let Some(parked) = idle.pop() {
                if Some(parked.id) == current {
                    return Ok(ConnLease::new(parked.conn, self, current));
                }
            }
        }
        let pre_open = store_id(db);
        let conn = open(db).map_err(|e| format!("store open failed: {e}"))?;
        let post_open = store_id(db);
        let lease_id = if pre_open.is_some() && pre_open == post_open {
            pre_open
        } else {
            None
        };
        Ok(ConnLease::new(conn, self, lease_id))
    }
}

fn idle_lock(mutex: &Mutex<Vec<Parked>>) -> std::sync::MutexGuard<'_, Vec<Parked>> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// A checked-out connection; parks back into its slot on drop.
pub struct ConnLease {
    conn: Option<Connection>,
    slot: Option<Arc<Slot>>,
    id: Option<StoreId>,
}

impl ConnLease {
    fn new(conn: Connection, slot: &Arc<Slot>, id: Option<StoreId>) -> Self {
        Self {
            conn: Some(conn),
            slot: Some(Arc::clone(slot)),
            id,
        }
    }
}

impl Deref for ConnLease {
    type Target = Connection;
    fn deref(&self) -> &Connection {
        self.conn
            .as_ref()
            .expect("lease holds its connection until drop")
    }
}

impl Drop for ConnLease {
    fn drop(&mut self) {
        let (Some(conn), Some(slot), Some(id)) = (self.conn.take(), self.slot.take(), self.id)
        else {
            return;
        };
        if !conn.is_autocommit() {
            return;
        }
        let mut idle = idle_lock(&slot.idle);
        if idle.len() < MAX_IDLE {
            idle.push(Parked { id, conn });
        }
    }
}

/// Read + primary connection parking shared by every worker on one store.
pub struct ConnPool {
    db_path: PathBuf,
    read_only: bool,
    read: Arc<Slot>,
    write: Arc<Slot>,
}

impl ConnPool {
    /// Pool over `db_path`; a read-only daemon's primary flavor is its read slot.
    pub fn new(db_path: &Path, read_only: bool) -> Self {
        Self {
            db_path: db_path.to_path_buf(),
            read_only,
            read: Arc::default(),
            write: Arc::default(),
        }
    }

    /// A read-only connection lease.
    pub fn read(&self) -> Result<ConnLease, String> {
        self.read
            .acquire(&self.db_path, cairn_store::conn::open_read_only)
    }

    /// The primary flavor: writable unless the daemon serves read-only. The
    /// writable open never creates the store: a storeless workspace must not
    /// materialize an empty db that blocks the next boot.
    pub fn primary(&self) -> Result<ConnLease, String> {
        if self.read_only {
            return self.read();
        }
        if !self.db_path.exists() {
            return Err(format!(
                "workspace store not initialized ({}); run `cairn build`",
                self.db_path.display()
            ));
        }
        self.write
            .acquire(&self.db_path, cairn_store::conn::open_writable)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_db(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "cairn-connpool-{tag}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("temp dir");
        dir.join("missing.kg")
    }

    #[test]
    fn primary_refuses_to_create_a_missing_store() {
        let db = temp_db("refuse");
        let err = match ConnPool::new(&db, false).primary() {
            Ok(_) => panic!("the writable flavor must refuse a storeless workspace"),
            Err(err) => err,
        };
        assert!(err.contains("not initialized"), "{err}");
        assert!(err.contains("cairn build"), "{err}");
        assert!(
            !db.exists(),
            "the writable flavor must not create the store file"
        );
        drop(ConnPool::new(&db, true).primary());
        assert!(
            !db.exists(),
            "the read-only flavor must not create the store file"
        );
        let _ = std::fs::remove_dir_all(db.parent().expect("parent"));
    }

    fn write_marker_db(path: &Path, marker: &str) {
        let conn = cairn_store::conn::open_writable(path).expect("create db");
        conn.execute_batch(&format!(
            "CREATE TABLE marker (v TEXT); INSERT INTO marker VALUES ('{marker}');"
        ))
        .expect("seed marker");
    }

    /// Move `staged` onto `db` the way a build swap does: rename, or copy into
    /// place where the open store cannot be renamed over.
    fn replace_store(staged: &Path, db: &Path) {
        if std::fs::rename(staged, db).is_err() {
            std::fs::copy(staged, db).expect("copy the replacement into place");
            let _ = std::fs::remove_file(staged);
        }
    }

    fn read_marker(conn: &Connection) -> String {
        conn.query_row("SELECT v FROM marker", [], |r| r.get(0))
            .expect("read marker")
    }

    #[test]
    fn swap_racing_with_open_is_never_parked_under_the_new_identity() {
        let db = temp_db("swap-race");
        let dir = db.parent().expect("parent");
        let staged = dir.join("staged.kg");
        write_marker_db(&db, "v1");
        write_marker_db(&staged, "v2");

        let slot = Arc::new(Slot::default());
        {
            let lease = slot
                .acquire(&db, |path| {
                    let conn = cairn_store::conn::open_read_only(path)?;
                    // A build swaps the replacement store over `db` after SQLite
                    // has opened the old file; Windows refuses a rename over an
                    // open file, so the replacement is copied into place there.
                    replace_store(&staged, path);
                    Ok(conn)
                })
                .expect("initial acquire");
            // A rename leaves the open handle on the old file; a copy into place
            // rewrites what the handle reads, so only the rename carries the premise.
            #[cfg(not(windows))]
            assert_eq!(read_marker(&lease), "v1");
            #[cfg(windows)]
            let _ = &lease;
        }

        let next = slot
            .acquire(&db, cairn_store::conn::open_read_only)
            .expect("next acquire");
        assert_eq!(
            read_marker(&next),
            "v2",
            "a handle opened before a racing swap must not be reused for the new store"
        );
        drop(next);
        let _ = std::fs::remove_dir_all(dir);
    }
}
