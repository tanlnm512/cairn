//! The frozen fixture: a conduit-mini store and knowledge bundle built by the `cairn` binary with
//! the hash embedder, then copied to scratch for every run.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use rusqlite::Connection;
use walkdir::WalkDir;

use crate::flow_bench::git_init;
use crate::parity::{copy_file, copy_tree};

pub(super) const STORE: &str = "store.kg";
pub(super) const BUNDLE: &str = "bundle";
const SOURCES: &str = "conduit-mini";

/// The fixture's store and bundle staged under `scratch`, which owns them.
pub(super) fn stage(fixture: &Path, scratch: &Path) -> Result<(PathBuf, PathBuf), String> {
    let store = fixture.join(STORE);
    if !store.is_file() || !fixture.join(BUNDLE).is_dir() {
        return Err(format!(
            "missing fixture {}; build it with `cargo xtask search-bench --build-fixture`",
            fixture.display()
        ));
    }
    let (db, bundle) = (scratch.join(STORE), scratch.join(BUNDLE));
    copy_file(&store, &db)?;
    copy_tree(&fixture.join(BUNDLE), &bundle)?;
    Ok((db, bundle))
}

struct Cairn<'a> {
    exe: &'a Path,
    home: PathBuf,
    bundle: PathBuf,
}

impl Cairn<'_> {
    fn run(&self, cwd: &Path, args: &[&str]) -> Result<(), String> {
        let mut cmd = Command::new(self.exe);
        for (key, _) in std::env::vars_os() {
            if key.to_string_lossy().starts_with("CAIRN_") {
                cmd.env_remove(key);
            }
        }
        let output = cmd
            .current_dir(cwd)
            .args(args)
            .env("CAIRN_HOME", &self.home)
            .env("CAIRN_KNOWLEDGE", &self.bundle)
            .env("CAIRN_EMBED_BACKEND", "hash")
            .env("CAIRN_TELEMETRY", "off")
            .env("NO_COLOR", "1")
            .output()
            .map_err(|err| format!("cannot run {}: {err}", self.exe.display()))?;
        if output.status.success() {
            return Ok(());
        }
        Err(format!(
            "cairn {} failed ({}): {}{}",
            args.join(" "),
            output.status,
            String::from_utf8_lossy(&output.stderr).trim(),
            String::from_utf8_lossy(&output.stdout).trim()
        ))
    }
}

fn arg(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// Build the store and bundle under `scratch`, then replace `fixture` with them.
pub(super) fn build(
    exe: &Path,
    bench: &Path,
    corpus: &Path,
    fixture: &Path,
    scratch: &Path,
) -> Result<(), String> {
    let repo = scratch.join(SOURCES);
    copy_tree(&bench.join(SOURCES), &repo)?;
    git_init(&repo)?;
    let cairn = Cairn {
        exe,
        home: scratch.join("home"),
        bundle: scratch.join(BUNDLE),
    };
    copy_tree(&corpus.join("seed"), &cairn.bundle)?;
    let (db, bundle) = (arg(&scratch.join(STORE)), arg(&cairn.bundle));
    cairn.run(&repo, &["index", "--workspace", &arg(&repo), "--db", &db])?;
    cairn.run(&repo, &["embed", "--db", &db])?;
    let documents = arg(&corpus.join("documents"));
    let import = [
        "knowledge",
        "import",
        &documents,
        "--db",
        &db,
        "--knowledge",
        &bundle,
    ];
    cairn.run(&repo, &import)?;
    cairn.run(&repo, &["knowledge", "embed", "--db", &db])?;
    let memory = ["memory", "embed", "--db", &db, "--knowledge", &bundle];
    cairn.run(&repo, &memory)?;
    freeze(&scratch.join(STORE), &cairn.bundle, fixture)
}

/// Write a compacted single-file store and the bundle's concept files, without locks or logs.
fn freeze(db: &Path, bundle: &Path, fixture: &Path) -> Result<(), String> {
    if fixture.exists() {
        fs::remove_dir_all(fixture).map_err(|err| format!("rm {}: {err}", fixture.display()))?;
    }
    fs::create_dir_all(fixture).map_err(|err| format!("mkdir {}: {err}", fixture.display()))?;
    let conn = Connection::open(db).map_err(|err| format!("open {}: {err}", db.display()))?;
    conn.execute("VACUUM INTO ?1", [arg(&fixture.join(STORE))])
        .map_err(|err| format!("compact {}: {err}", db.display()))?;
    for entry in WalkDir::new(bundle).sort_by_file_name() {
        let entry = entry.map_err(|err| format!("walk {}: {err}", bundle.display()))?;
        let name = entry.file_name().to_string_lossy();
        if !entry.file_type().is_file() || name.starts_with('.') || name == "log.md" {
            continue;
        }
        let rel = entry
            .path()
            .strip_prefix(bundle)
            .map_err(|err| err.to_string())?;
        let target = fixture.join(BUNDLE).join(rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)
                .map_err(|err| format!("mkdir {}: {err}", parent.display()))?;
        }
        copy_file(entry.path(), &target)?;
    }
    Ok(())
}
