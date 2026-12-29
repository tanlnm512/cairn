//! Central-store path resolution keyed by workspace.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use sha2::{Digest, Sha256};

/// Longest a registry writer waits for the one ahead of it.
const REGISTRY_LOCK_WAIT: Duration = Duration::from_secs(5);

/// Effective CAIRN_HOME: `~`-expanded env value when set, else `~/.cairn`.
pub fn cairn_home() -> Option<PathBuf> {
    cairn_store::paths::cairn_home()
}

/// `~`-expanded, absolute CAIRN_HOME.
pub fn current_cairn_home() -> PathBuf {
    cairn_store::paths::current_cairn_home()
}

/// The `workspaces.json` location under the absolute cairn home.
pub fn registry_path() -> PathBuf {
    cairn_store::paths::registry_path()
}

/// `Path.resolve()` (non-strict): absolute with symlinks resolved where possible.
pub fn resolve_path(path: &Path) -> PathBuf {
    cairn_store::paths::resolve_path(path)
}

/// Stable short key for a workspace path (sha256 prefix).
pub fn store_key(workspace: &Path) -> String {
    let digest = Sha256::digest(workspace.to_string_lossy().as_bytes());
    let hex = digest
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<String>();
    hex[..16].to_string()
}

/// Resolved locations for one workspace's cairn data.
#[derive(Debug, Clone)]
pub struct StorePaths {
    pub workspace: PathBuf,
    pub home: PathBuf,
    pub db: PathBuf,
    pub knowledge: PathBuf,
}

impl StorePaths {
    /// Create the store directories if missing.
    pub fn ensure(&self) -> std::io::Result<&Self> {
        std::fs::create_dir_all(&self.home)?;
        std::fs::create_dir_all(&self.knowledge)?;
        Ok(self)
    }
}

/// The {workspace_abs_path: key} registry, sorted by path; empty when absent/corrupt.
pub fn load_registry() -> BTreeMap<String, String> {
    cairn_store::paths::load_registry()
}

/// The registry, sorted by path: an empty map for a missing file, Err naming the file when it is not a JSON object.
pub fn try_load_registry() -> Result<BTreeMap<String, String>, String> {
    cairn_store::paths::try_load_registry()
}

/// Persist the registry atomically (tmp file + rename), serialized on the
/// registry lock; Err rather than replace a file that is not a JSON object.
pub fn save_registry(reg: &BTreeMap<String, String>) -> std::io::Result<()> {
    let _lock = lock_registry()?;
    readable_registry()?;
    write_registry(reg)
}

/// Load the registry, let `edit` change it and persist it under one hold of
/// the registry lock.
pub fn update_registry(edit: impl FnOnce(&mut BTreeMap<String, String>)) -> std::io::Result<()> {
    let _lock = lock_registry()?;
    let mut reg = readable_registry()?;
    edit(&mut reg);
    write_registry(&reg)
}

/// The registry for a writer: an empty map for a missing file, Err naming the file when it is not a JSON object.
fn readable_registry() -> std::io::Result<BTreeMap<String, String>> {
    try_load_registry().map_err(std::io::Error::other)
}

/// The registry's exclusive flock; writers queue on it for REGISTRY_LOCK_WAIT.
fn lock_registry() -> std::io::Result<cairn_store::swap::BuildLock> {
    let lock = registry_dir()?.join("workspaces.json.lock");
    cairn_store::swap::lock_file(&lock, REGISTRY_LOCK_WAIT).map_err(std::io::Error::other)
}

/// The registry file's directory, created when absent.
fn registry_dir() -> std::io::Result<PathBuf> {
    let path = registry_path();
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .map(Path::to_path_buf)
        .ok_or_else(|| {
            std::io::Error::other(format!("{} has no parent directory", path.display()))
        })?;
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

/// Serialize `reg` and rename it over the registry file.
fn write_registry(reg: &BTreeMap<String, String>) -> std::io::Result<()> {
    registry_dir()?;
    let path = registry_path();
    let mut value = serde_json::Map::new();
    for (ws, key) in reg {
        value.insert(ws.clone(), serde_json::Value::String(key.clone()));
    }
    let body = serde_json::to_string_pretty(&value).map_err(std::io::Error::other)?;
    crate::targz::write_renamed_with(
        &path,
        format!("{body}\n").as_bytes(),
        &crate::targz::AtomicOpts::default(),
    )
}

/// Which workspace cairn is operating on: explicit > env > registered ancestor > cwd.
pub fn resolve_workspace(explicit: Option<&Path>) -> PathBuf {
    if let Some(ws) = explicit {
        return resolve_path(ws);
    }
    if let Ok(ws) = std::env::var("CAIRN_WORKSPACE")
        && !ws.is_empty()
    {
        return resolve_path(Path::new(&ws));
    }
    let reg = load_registry();
    if !reg.is_empty()
        && let Ok(cwd) = std::env::current_dir()
    {
        let mut here = resolve_path(&cwd);
        loop {
            if reg.contains_key(&here.to_string_lossy().to_string()) {
                return here;
            }
            if !here.pop() {
                break;
            }
        }
    }
    std::env::current_dir()
        .map(|cwd| resolve_path(&cwd))
        .unwrap_or_default()
}

/// StorePaths for the context; CAIRN_DB/CAIRN_KNOWLEDGE override, no writes.
pub fn resolve_store(explicit: Option<&Path>) -> StorePaths {
    let workspace = resolve_workspace(explicit);
    let key = store_key(&workspace);
    let home = current_cairn_home().join(&key);
    let db = std::env::var("CAIRN_DB").ok().filter(|v| !v.is_empty());
    let knowledge = std::env::var("CAIRN_KNOWLEDGE")
        .ok()
        .filter(|v| !v.is_empty());
    StorePaths {
        workspace,
        home: home.clone(),
        db: db.map(PathBuf::from).unwrap_or_else(|| home.join(".kg")),
        knowledge: knowledge
            .map(PathBuf::from)
            .unwrap_or_else(|| home.join(".knowledge")),
    }
}

/// A db path's directory; the current directory for a bare relative name.
pub(crate) fn db_dir(db: &Path) -> &Path {
    db.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
}

/// The default knowledge bundle: `CAIRN_KNOWLEDGE`, else the `--db` sibling
/// `.knowledge`, else the resolved store's bundle.
pub(crate) fn knowledge_default_for(db: Option<&str>) -> PathBuf {
    let store = resolve_store(None);
    if std::env::var_os("CAIRN_KNOWLEDGE").is_some_and(|v| !v.is_empty()) {
        return store.knowledge;
    }
    match db {
        Some(db) => db_dir(Path::new(db)).join(".knowledge"),
        None => store.knowledge,
    }
}

/// Registered workspace whose canonical store backs this db.
pub(crate) fn registered_store_workspace(db: &str) -> Option<String> {
    let resolved = std::fs::canonicalize(db).ok()?;
    let home = cairn_home()?;
    load_registry()
        .into_iter()
        .find(|(_, key)| {
            std::fs::canonicalize(home.join(key).join(".kg")).is_ok_and(|p| p == resolved)
        })
        .map(|(workspace, _)| workspace)
}

/// Registered workspace whose canonical store backs this db, else resolve_workspace.
pub(crate) fn conn_store_workspace(db: &str) -> String {
    registered_store_workspace(db)
        .unwrap_or_else(|| resolve_workspace(None).to_string_lossy().into_owned())
}

/// Register a workspace (creates its store dirs + registry entry).
pub fn register_workspace(workspace: &Path) -> std::io::Result<StorePaths> {
    let ws = resolve_path(workspace);
    let key = store_key(&ws);
    let home = current_cairn_home().join(&key);
    let paths = StorePaths {
        workspace: ws.clone(),
        home: home.clone(),
        db: home.join(".kg"),
        knowledge: home.join(".knowledge"),
    };
    paths.ensure()?;
    update_registry(|reg| {
        reg.insert(ws.to_string_lossy().to_string(), key);
    })?;
    Ok(paths)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn store_key_is_the_sha256_prefix_of_the_path() {
        // printf %s /tmp/ws | shasum -a 256 | cut -c1-16
        let key = store_key(Path::new("/tmp/ws"));
        assert_eq!(key, "b011ea26cc731e1a");
    }

    #[test]
    fn resolve_path_normalizes_lexically_when_missing() {
        let cwd = std::env::current_dir().expect("cwd");
        let resolved = resolve_path(Path::new("a/../b"));
        assert_eq!(resolved, resolve_path(&cwd).join("b"));
    }

    #[test]
    fn registry_round_trips_sorted() {
        let env = crate::test_env::EnvScope::new("registry");
        let dir = env.dir().join(".cairn");
        std::fs::create_dir_all(&dir).expect("dir");
        // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
        unsafe { std::env::set_var("CAIRN_HOME", &dir) };
        let key_a = store_key(Path::new("/a"));
        let key_b = store_key(Path::new("/b"));
        let mut reg = load_registry();
        reg.insert("/b".into(), key_b.clone());
        reg.insert("/a".into(), key_a.clone());
        save_registry(&reg).expect("save");
        let loaded = load_registry();
        let keys: Vec<&String> = loaded.keys().collect();
        assert_eq!(keys, ["/a", "/b"]);
        assert_eq!(loaded.get("/a").map(String::as_str), Some(key_a.as_str()));
        assert_eq!(loaded.get("/b").map(String::as_str), Some(key_b.as_str()));
    }

    #[test]
    fn store_paths_are_absolute_for_a_relative_or_missing_home() {
        let _env = crate::test_env::EnvScope::new("absolute-home");
        // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
        unsafe { std::env::set_var("CAIRN_HOME", "relative-cairn-home") };
        let store = resolve_store(None);
        let tail = Path::new("relative-cairn-home").join(store_key(&store.workspace));
        for path in [&store.home, &store.db, &store.knowledge] {
            assert!(path.is_absolute(), "{path:?}");
        }
        assert!(store.home.ends_with(&tail), "{:?}", store.home);
        assert!(store.db.ends_with(tail.join(".kg")), "{:?}", store.db);
        assert!(
            store.knowledge.ends_with(tail.join(".knowledge")),
            "{:?}",
            store.knowledge
        );

        // SAFETY: still holding the env lock; every value is restored on drop.
        unsafe {
            std::env::remove_var("CAIRN_HOME");
            std::env::remove_var("HOME");
            std::env::remove_var("USERPROFILE");
        }
        let store = resolve_store(None);
        for path in [&store.home, &store.db, &store.knowledge] {
            assert!(path.is_absolute(), "{path:?}");
        }
        assert!(
            store
                .home
                .ends_with(Path::new(".cairn").join(store_key(&store.workspace))),
            "{:?}",
            store.home
        );
    }

    #[test]
    fn register_workspace_refuses_to_replace_an_unparseable_registry() {
        let _env = crate::test_env::EnvScope::new("corrupt-registry");
        registry_dir().expect("registry dir");
        let corrupt = "{ \"/kept\": \"0123456789abcdef\",\n";
        std::fs::write(registry_path(), corrupt).expect("corrupt registry");
        let err =
            register_workspace(Path::new("/ws")).expect_err("an unparseable registry must stand");
        assert!(
            err.to_string().contains("workspaces.json"),
            "the error must name the file: {err}"
        );
        assert_eq!(std::fs::read_to_string(registry_path()).unwrap(), corrupt);
    }

    #[test]
    fn registry_writers_queue_on_the_lock_and_keep_concurrent_entries() {
        let _env = crate::test_env::EnvScope::new("registry-lock");
        registry_dir().expect("registry dir");
        // Registry keys are the resolved form of each path, whatever the platform.
        let key_of = |raw: &str| resolve_path(Path::new(raw)).to_string_lossy().into_owned();
        let (key_a, key_b) = (key_of("/ws-a"), key_of("/ws-b"));
        let held = lock_registry().expect("hold the registry lock");
        let writer = std::thread::spawn(|| {
            register_workspace(Path::new("/ws-b")).expect("register while the lock is held");
        });
        std::thread::sleep(Duration::from_millis(200));
        assert!(
            !writer.is_finished(),
            "a registry writer must wait for the lock"
        );
        let holder = BTreeMap::from([(key_a.clone(), store_key(Path::new("/ws-a")))]);
        write_registry(&holder).expect("the lock holder's write");
        drop(held);
        writer.join().expect("writer thread");
        let mut keys: Vec<String> = load_registry().keys().cloned().collect();
        keys.sort();
        assert_eq!(keys, [key_a, key_b]);
    }
}
