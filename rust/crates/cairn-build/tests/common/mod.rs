//! Shared harness for cairn-build integration tests: embedding env guard and temp dirs.
#![allow(dead_code)]

use std::ffi::{OsStr, OsString};
use std::path::PathBuf;
use std::sync::{Mutex, MutexGuard};

static EMBED_ENV_LOCK: Mutex<()> = Mutex::new(());

/// A fresh directory under the system temp dir, named for `tag`, this process and the clock.
pub fn temp_root(tag: &str) -> PathBuf {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-{tag}-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

/// Pins embedding environment variables for one test and restores them on drop.
pub struct EmbedEnv {
    saved: Vec<(&'static str, Option<OsString>)>,
    _guard: MutexGuard<'static, ()>,
}

impl EmbedEnv {
    /// Lock the env mutex and apply each `(key, value)` pair (`None` removes the variable).
    pub fn set_os(values: &[(&'static str, Option<&OsStr>)]) -> Self {
        let guard = EMBED_ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let saved: Vec<_> = values
            .iter()
            .map(|(key, _)| (*key, std::env::var_os(key)))
            .collect();
        // SAFETY: EMBED_ENV_LOCK serializes every env-mutating test in this binary.
        unsafe {
            for (key, value) in values {
                match value {
                    Some(value) => std::env::set_var(key, value),
                    None => std::env::remove_var(key),
                }
            }
        }
        Self {
            saved,
            _guard: guard,
        }
    }

    /// Lock the env mutex and apply each UTF-8 `(key, value)` pair.
    pub fn set(values: &[(&'static str, Option<&str>)]) -> Self {
        let os_values: Vec<_> = values
            .iter()
            .map(|(k, v)| (*k, v.map(OsStr::new)))
            .collect();
        Self::set_os(&os_values)
    }

    /// Pin `CAIRN_EMBED_BACKEND=hash`.
    pub fn hash() -> Self {
        Self::set(&[("CAIRN_EMBED_BACKEND", Some("hash"))])
    }

    /// Pin the server embedding backend pointing at `base`.
    pub fn server(base: &str) -> Self {
        Self::set(&[
            ("CAIRN_EMBED_BACKEND", Some("server")),
            ("CAIRN_EMBED_BASE_URL", Some(base)),
            ("CAIRN_EMBED_SERVER_MODEL", Some("bge-m3")),
            ("CAIRN_EMBED_MODEL_STAMP", None),
            ("CAIRN_EMBED_API_KEY", None),
        ])
    }

    /// Pin an unrecognized `CAIRN_EMBED_BACKEND` value.
    pub fn unknown_backend() -> Self {
        Self::set(&[("CAIRN_EMBED_BACKEND", Some("no-such-backend"))])
    }
}

impl Drop for EmbedEnv {
    fn drop(&mut self) {
        // SAFETY: the guard is still held.
        unsafe {
            for (key, value) in &self.saved {
                match value {
                    Some(previous) => std::env::set_var(key, previous),
                    None => std::env::remove_var(key),
                }
            }
        }
    }
}
