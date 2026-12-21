//! The registered workspace stores that `--all-stores` searches.

use std::path::{Path, PathBuf};

use crate::tools_search::cairn_home;

/// One registered workspace and where its store lives under the cairn home.
pub struct RegisteredStore {
    pub workspace: String,
    pub key: String,
    pub home: PathBuf,
    pub db: PathBuf,
}

impl RegisteredStore {
    /// `missing` / `unindexed` / `ok` from the filesystem alone.
    pub fn state(&self) -> &'static str {
        classify_store(&self.home, &self.db)
    }
}

/// Every registered store, workspace-sorted; empty when no cairn home
/// resolves, Err with the loader's message for an unreadable registry.
/// The loader drops entries whose key is not a canonical store key.
pub fn try_registered_stores() -> Result<Vec<RegisteredStore>, String> {
    let Some(home) = cairn_home() else {
        return Ok(Vec::new());
    };
    let registry = cairn_store::paths::try_load_registry()?;
    Ok(registry
        .into_iter()
        .map(|(workspace, key)| {
            let store_home = home.join(&key);
            RegisteredStore {
                workspace,
                db: store_home.join(".kg"),
                home: store_home,
                key,
            }
        })
        .collect())
}

/// `try_registered_stores` with an unreadable registry read as empty.
pub fn registered_stores() -> Vec<RegisteredStore> {
    try_registered_stores().unwrap_or_default()
}

/// `missing` / `unindexed` / `ok` from the filesystem alone.
pub fn classify_store(home: &Path, db: &Path) -> &'static str {
    if !home.is_dir() {
        return "missing";
    }
    if !db.is_file() {
        return "unindexed";
    }
    "ok"
}
