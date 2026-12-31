// F1
//! `cairn update` does what `sync` does; its `--file` form warns, is refused under the build lock
//! and is recorded.

mod common;

use common::{Fixture, Run, run_cairn};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

use regex::Regex;
use rusqlite::Connection;

const NOTICE: &str = "'cairn update' is now 'cairn sync'.\n";

#[test]
fn build_and_update_record_build_runs() {
    let fx = Fixture::new("build-runs");
    fx.build();
    assert_eq!(fx.build_runs(), [("build".to_string(), Some(1))]);

    std::fs::write(
        fx.repo.join("mod.py"),
        "def one():\n    return 1\n\n\ndef two():\n    return 2\n",
    )
    .expect("edit source");
    let (ok, out) = fx.update_file(&fx.repo.join("mod.py"));
    assert!(ok, "{out}");
    assert_eq!(
        fx.build_runs(),
        [
            ("sync".to_string(), Some(1)),
            ("build".to_string(), Some(1)),
        ]
    );
}

#[test]
fn update_file_zero_change_warns_without_a_success_line() {
    let fx = Fixture::new("update-file");
    std::fs::write(fx.repo.join("NOTES.md"), "# notes\n").expect("non-source");
    fx.build();

    // A non-source edit is the hook's zero-change path: warning only.
    let (ok, out) = fx.update_file(&fx.repo.join("NOTES.md"));
    assert!(ok, "{out}");
    assert!(out.contains("no reindexable change for NOTES.md"), "{out}");
    assert!(!out.contains("Reindexed"), "{out}");

    std::fs::write(
        fx.repo.join("mod.py"),
        "def one():\n    return 1\n\n\ndef two():\n    return 2\n",
    )
    .expect("edit source");
    let (ok, out) = fx.update_file(&fx.repo.join("mod.py"));
    assert!(ok, "{out}");
    assert!(out.contains("Reindexed mod.py"), "{out}");
}

#[test]
fn update_file_is_refused_while_the_build_lock_is_held() {
    let fx = Fixture::new("update-file-lock");
    fx.build();
    std::fs::write(
        fx.repo.join("mod.py"),
        "def one():\n    return 1\n\n\ndef two():\n    return 2\n",
    )
    .expect("edit source");

    let lock = cairn_store::swap::build_lock(Path::new(&fx.db)).expect("hold build lock");
    let (ok, out) = fx.update_file(&fx.repo.join("mod.py"));
    assert!(
        !ok,
        "update --file must be refused under the build lock: {out}"
    );
    assert!(out.contains("Cannot acquire build lock"), "{out}");
    assert!(!out.contains("Reindexed"), "{out}");
    drop(lock);

    let (ok, out) = fx.update_file(&fx.repo.join("mod.py"));
    assert!(ok, "{out}");
    assert!(out.contains("Reindexed mod.py"), "{out}");
}

fn git(repo: &Path, args: &[&str]) {
    let output = Command::new("git")
        .args(args)
        .current_dir(repo)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.invalid")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.invalid")
        .output()
        .expect("run git");
    assert!(output.status.success(), "git {args:?}: {output:?}");
}

fn copy_folder(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).expect("folder");
    for entry in std::fs::read_dir(from).expect("list") {
        let entry = entry.expect("entry");
        let target = to.join(entry.file_name());
        if entry.file_type().expect("type").is_dir() {
            copy_folder(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).expect("copy");
        }
    }
}

/// Every file below `dir`, but for the lock and journal files of a store.
fn files(dir: &Path) -> BTreeSet<PathBuf> {
    let mut found = BTreeSet::new();
    let mut folders = vec![dir.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("list") {
            let path = entry.expect("entry").path();
            let name = path.to_string_lossy().into_owned();
            if path.is_dir() {
                if !name.ends_with(".git") {
                    folders.push(path);
                }
            } else if !["-wal", "-shm", ".lock", ".probe"]
                .iter()
                .any(|suffix| name.ends_with(suffix))
            {
                found.insert(path.strip_prefix(dir).expect("below").to_path_buf());
            }
        }
    }
    found
}

/// A memory last written a month ago.
fn stale_memory(knowledge: &Path) {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .expect("clock")
        .as_secs();
    let at = cairn_query::tools_km::format_iso_utc((now - 30 * 86_400) as i64);
    let folder = knowledge.join("memory").join("raw");
    std::fs::create_dir_all(&folder).expect("tier folder");
    let text = format!(
        "---\ntype: Raw-pattern\ntitle: Old\ngenerated:\n  by: test\n  at: '{at}'\n\
         okf_version: '0.2'\nmemory_status: raw\nmemory_tier: raw\nmemory_type: pattern\n\
         ---\n\nBody.\n"
    );
    std::fs::write(folder.join("old.md"), text).expect("memory");
}

/// An indexed repository with a closure, a confirmed flow and a stale memory, then changed, new
/// and deleted files. `copy` keeps that state so that a run can be repeated from it.
struct Twice {
    /// Removes the folders when the test ends.
    _temp: Fixture,
    state: PathBuf,
    copy: PathBuf,
}

/// What one command left behind.
#[derive(Debug, PartialEq)]
struct Outcome {
    code: Option<i32>,
    stdout: String,
    stderr: String,
    rows: BTreeMap<&'static str, BTreeSet<String>>,
    files: BTreeSet<String>,
}

impl Twice {
    fn new() -> Twice {
        let fx = Fixture::new("update-as-sync");
        // The store, its knowledge folder and the workspace are all restored together.
        let state = fx.home.join("state");
        let repo = state.join("ws").join("repo");
        std::fs::create_dir_all(&repo).expect("repository");
        git(&repo, &["init", "-q", "-b", "main"]);
        let app = "def entry():\n    return helper()\n\n\ndef helper():\n    return 1\n";
        std::fs::write(repo.join("app.py"), app).expect("source");
        std::fs::write(repo.join("gone.py"), "def gone():\n    return 1\n").expect("source");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "first"]);

        let twice = Twice {
            copy: fx.home.join("copy"),
            state,
            _temp: fx,
        };
        for args in [
            &["index", "--with-closure"][..],
            &["story", "Enter", "--entry", "entry", "--confirm"],
        ] {
            let run = twice.cairn(args);
            assert!(run.ok(), "{args:?}: {}", run.report());
        }
        stale_memory(&twice.knowledge());
        stale_memory(&twice.path("other-knowledge"));

        let changed =
            app.replace("return 1", "return added()") + "\n\ndef added():\n    return 2\n";
        std::fs::write(repo.join("app.py"), changed).expect("edit");
        std::fs::write(repo.join("new.py"), "def fresh():\n    return 1\n").expect("new");
        std::fs::remove_file(repo.join("gone.py")).expect("delete");
        git(&repo, &["add", "-A"]);
        git(&repo, &["commit", "-q", "-m", "second"]);
        copy_folder(&twice.state, &twice.copy);
        twice
    }

    fn path(&self, relative: &str) -> PathBuf {
        self.state.join("ws").join(relative)
    }

    /// The store the workspace resolves to without `--db`.
    fn store(&self) -> PathBuf {
        let home = self.state.join("home");
        std::fs::read_dir(home)
            .expect("cairn home")
            .map(|entry| entry.expect("entry").path().join(".kg"))
            .find(|store| store.is_file())
            .expect("the store of the workspace")
    }

    fn knowledge(&self) -> PathBuf {
        self.store().with_file_name(".knowledge")
    }

    fn cairn(&self, args: &[&str]) -> Run {
        let env = [("CAIRN_TELEMETRY", "on")];
        let cwd = self.state.join("ws");
        run_cairn(&self.state.join("home"), Some(&cwd), &env, args, None)
    }

    /// Run `command` with `options` from the kept state.
    fn outcome(&self, command: &str, options: &[&str]) -> Outcome {
        std::fs::remove_dir_all(&self.state).expect("clear");
        copy_folder(&self.copy, &self.state);
        let run = self.cairn(&[&[command][..], options].concat());
        let timing = Regex::new(r"\d+(\.\d+)?s\b").expect("pattern");
        let archived = Regex::new(r"old-[0-9a-f]+\.md").expect("pattern");
        let conn = Connection::open(self.store()).expect("open store");
        let rows = [
            ("symbols", "SELECT name FROM symbols"),
            (
                "closure",
                "SELECT source_id || ' ' || target_name FROM transitive_edges",
            ),
            ("runs", "SELECT kind || ' ' || files FROM build_runs"),
        ]
        .map(|(table, sql)| {
            let mut statement = conn.prepare(sql).expect("query");
            let found = statement
                .query_map([], |row| row.get::<_, String>(0))
                .expect("rows")
                .map(|row| row.expect("row"))
                .collect();
            (table, found)
        });
        Outcome {
            code: run.code,
            stdout: timing.replace_all(&run.stdout, "Ns").into_owned(),
            stderr: run.stderr,
            rows: rows.into(),
            files: files(&self.state)
                .iter()
                // An archived memory is named for the moment it moved.
                .map(|path| {
                    let path = path.to_string_lossy();
                    archived.replace(&path, "old.md").into_owned()
                })
                .collect(),
        }
    }
}

#[test]
fn update_does_what_sync_does() {
    let twice = Twice::new();
    let db = twice.store().to_str().expect("utf8").to_string();
    let other = twice.path("other-knowledge");
    let other = other.to_str().expect("utf8");

    for options in [
        &[][..],
        &["--repo", "repo"],
        &["--diff-ref", "HEAD~1..HEAD"],
        &["--file", "repo/app.py"],
        &["--no-decay"],
        &["--knowledge", other],
        &["--db", &db],
    ] {
        let synced = twice.outcome("sync", options);
        let mut updated = twice.outcome("update", options);
        assert_eq!(synced.code, Some(0), "{options:?}: {synced:?}");
        let rest = updated.stderr.strip_prefix(NOTICE);
        updated.stderr = rest
            .unwrap_or_else(|| panic!("{options:?}: no notice in {updated:?}"))
            .to_string();
        assert_eq!(updated, synced, "{options:?}");
    }

    for pair in [
        &["--diff-ref", "HEAD"][..],
        &["--no-decay"],
        &["--knowledge", other],
    ] {
        let options = [&["--file", "repo/app.py"][..], pair].concat();
        for command in ["sync", "update"] {
            let refused = twice.outcome(command, &options);
            assert_eq!(refused.code, Some(2), "{command} {pair:?}: {refused:?}");
            assert!(!refused.stderr.contains(NOTICE), "{refused:?}");
        }
    }

    let help = twice.cairn(&["update", "--help"]);
    assert!(help.ok(), "{}", help.report());
    assert!(
        help.stdout.contains("Usage: cairn update [OPTIONS]"),
        "{}",
        help.report()
    );
}
