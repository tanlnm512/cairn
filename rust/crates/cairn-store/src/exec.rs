//! Executable lookup on PATH, shared by daemon launch and client detection.

use std::path::{Path, PathBuf};

/// Executable candidate paths for `name` inside `dir`: PATHEXT extensions on
/// Windows (the plain name last), the plain name only elsewhere.
pub fn exec_candidates(dir: &Path, name: &str) -> Vec<PathBuf> {
    #[cfg(windows)]
    {
        let mut out: Vec<PathBuf> = std::env::var("PATHEXT")
            .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
            .split(';')
            .filter(|ext| !ext.is_empty())
            .map(|ext| dir.join(format!("{name}{ext}")))
            .collect();
        out.push(dir.join(name));
        out
    }
    #[cfg(not(windows))]
    {
        vec![dir.join(name)]
    }
}

/// First executable `name` on `PATH` (exec bit required on Unix); None when absent.
pub fn which(name: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for cand in exec_candidates(&dir, name) {
            if is_executable(&cand) {
                return Some(cand);
            }
        }
    }
    None
}

/// True when `path` is a regular file (symlinks followed) that carries an exec
/// bit on Unix; the check `which` applies to a candidate.
pub fn is_executable(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn exec_candidates_cover_the_plain_name_on_this_platform() {
        let dir = Path::new("/bin");
        let cands = exec_candidates(dir, "cairn");
        assert!(cands.contains(&dir.join("cairn")));
        if cfg!(windows) {
            let exe = dir.join("cairn.exe").to_string_lossy().to_string();
            assert!(
                cands
                    .iter()
                    .any(|c| c.to_string_lossy().eq_ignore_ascii_case(&exe)),
                "candidates must cover cairn.exe: {cands:?}"
            );
        } else {
            assert_eq!(cands.len(), 1);
        }
    }

    #[cfg(unix)]
    #[test]
    fn which_requires_the_exec_bit_and_skips_dead_files() {
        let _guard = crate::ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let root = std::env::temp_dir().join(format!("cairn-which-{}", std::process::id()));
        let dead_dir = root.join("dead");
        let live_dir = root.join("live");
        fs::create_dir_all(&dead_dir).expect("dir");
        fs::create_dir_all(&live_dir).expect("dir");
        let name = format!("cairn-which-probe-{}", std::process::id());
        let dead = dead_dir.join(&name);
        let live = live_dir.join(&name);
        fs::write(&dead, b"probe").expect("probe");
        fs::write(&live, b"probe").expect("probe");
        set_exec(&live, true);
        let old = std::env::var_os("PATH");
        // SAFETY: ENV_LOCK held; restored before returning.
        unsafe {
            std::env::set_var(
                "PATH",
                std::env::join_paths([&dead_dir, &live_dir]).expect("path"),
            );
        }
        let found = which(&name);
        // SAFETY: restoring the saved value.
        unsafe {
            match &old {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
        }
        assert_eq!(found, Some(live.clone()), "the dead file must be skipped");

        set_exec(&live, false);
        // SAFETY: ENV_LOCK held; restored before returning.
        unsafe {
            std::env::set_var("PATH", &live_dir);
        }
        let found = which(&name);
        // SAFETY: restoring the saved value.
        unsafe {
            match old {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
        }
        assert_eq!(
            found, None,
            "a file without the exec bit is not an executable"
        );
        let _ = fs::remove_dir_all(&root);
    }

    #[cfg(unix)]
    fn set_exec(path: &Path, on: bool) {
        use std::os::unix::fs::PermissionsExt as _;
        let mode = if on { 0o755 } else { 0o644 };
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).expect("chmod");
    }

    #[cfg(windows)]
    #[test]
    fn which_finds_a_plain_file_on_windows() {
        let _guard = crate::ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let dir = std::env::temp_dir().join(format!("cairn-which-{}", std::process::id()));
        fs::create_dir_all(&dir).expect("dir");
        let name = format!("cairn-which-probe-{}", std::process::id());
        let plain = dir.join(&name);
        fs::write(&plain, b"probe").expect("probe");
        let old = std::env::var_os("PATH");
        // SAFETY: ENV_LOCK held; restored before returning.
        unsafe {
            std::env::set_var("PATH", &dir);
        }
        let found = which(&name);
        // SAFETY: restoring the saved value.
        unsafe {
            match old {
                Some(v) => std::env::set_var("PATH", v),
                None => std::env::remove_var("PATH"),
            }
        }
        assert_eq!(found, Some(plain));
        let _ = fs::remove_dir_all(&dir);
    }
}
