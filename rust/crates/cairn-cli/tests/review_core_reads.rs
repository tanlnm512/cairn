// F2
//! Store-lifecycle and graph-read contracts of the core commands.

mod common;
use common::*;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Two functions, the first calling the second.
const CALLER: &str = "def one():\n    two()\n\n\ndef two():\n    return 2\n";

/// `CALLER` after an edit that adds a third function.
const DRIFTED: &str =
    "def one():\n    two()\n\n\ndef two():\n    return 2\n\n\ndef three():\n    return 3\n";

fn command(home: &Path, cwd: Option<&Path>, env: &[(&str, &str)], args: &[&str]) -> Command {
    cairn_command(home, cwd, env, args)
}

fn cli(home: &Path, cwd: Option<&Path>, env: &[(&str, &str)], args: &[&str]) -> Run {
    run_cairn(home, cwd, env, args, None)
}

/// Build the fixture workspace into its home-default store (`<CAIRN_HOME>/<key>/.kg`).
fn build_central(fx: &Fixture, source: &str) -> String {
    std::fs::write(fx.repo.join("mod.py"), source).expect("source");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["build", "--workspace", fx.ws.to_str().expect("utf8")],
    );
    assert!(run.ok(), "build failed: {}{}", run.stdout, run.stderr);
    central_store(&fx.home, &fx.ws)
}

/// Run `cairn build` over the fixture workspace into its custom `--db` store.
fn build(fx: &Fixture, source: &str) {
    std::fs::write(fx.repo.join("mod.py"), source).expect("source");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "build",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
    );
    assert!(run.ok(), "build failed: {}{}", run.stdout, run.stderr);
}

/// The fixture workspace's central store (`<CAIRN_HOME>/<key>/.kg`).
fn central_store(home: &Path, ws: &Path) -> String {
    home.join(cairn_cli::store_paths::store_key(ws))
        .join(".kg")
        .to_str()
        .expect("utf8 store")
        .to_string()
}

/// Register the fixture workspace without building.
fn register(fx: &Fixture) {
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "init",
            "--no-build",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
        ],
    );
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
}

/// First column of `sql` over `db`, one string per row.
fn column(db: &str, sql: &str) -> Vec<String> {
    let conn = rusqlite::Connection::open(db).expect("open store");
    let mut stmt = conn.prepare(sql).expect("prepare");
    let rows = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .expect("query")
        .map(|row| row.expect("row"))
        .collect();
    drop(stmt);
    drop(conn);
    rows
}

/// Files left next to a store (`-wal`, `-shm`, `.build.lock`, `.probe`).
fn sidecars(db: &Path) -> Vec<String> {
    let parent = db.parent().expect("parent");
    let stem = db
        .file_name()
        .expect("file name")
        .to_string_lossy()
        .into_owned();
    std::fs::read_dir(parent)
        .expect("dir")
        .filter_map(|entry| entry.ok())
        .map(|entry| entry.file_name().to_string_lossy().into_owned())
        .filter(|name| name.starts_with(&stem))
        .collect()
}

fn git(dir: &Path, args: &[&str]) {
    let ok = Command::new("git")
        .args([
            "-c",
            "user.email=cairn@example.com",
            "-c",
            "user.name=cairn",
            "-c",
            "commit.gpgsign=false",
        ])
        .args(args)
        .current_dir(dir)
        .status()
        .expect("git")
        .success();
    assert!(ok, "git {args:?} failed");
}

// --- Read-path drift repair and probe stamping -----------------------------------

#[test]
fn a_failed_drift_repair_answers_from_the_graph_with_a_banner() {
    let fx = Fixture::new("repair-banner");
    let db = build_central(&fx, CALLER);
    std::fs::remove_file(fx.repo.join("mod.py")).expect("remove source");
    // A directory where the drifted file was: every read of it fails.
    std::fs::create_dir(fx.repo.join("mod.py")).expect("unreadable drifted path");

    for args in [
        vec!["def", "one", "--db", db.as_str()],
        vec!["callers", "two", "--db", db.as_str()],
        vec!["search", "--json", "one*", "--db", db.as_str()],
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert!(
            run.stderr.contains("Stale graph: refresh failed:"),
            "{args:?}: banner missing: {}{}",
            run.stdout,
            run.stderr
        );
        assert!(
            !run.stderr.contains("cannot open"),
            "{args:?}: the real cause is hidden: {}",
            run.stderr
        );
        assert!(run.ok(), "{args:?}: {}{}", run.stdout, run.stderr);
    }
}

#[test]
fn no_refresh_does_not_stamp_over_unrepaired_drift() {
    let fx = Fixture::new("no-refresh-stamp");
    let db = build_central(&fx, CALLER);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("drift");
    let probe = PathBuf::from(format!("{db}.probe"));
    let _ = std::fs::remove_file(&probe);

    let first = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "one", "--no-refresh", "--db", db.as_str()],
    );
    assert!(first.stderr.contains("Stale graph:"), "{}", first.stderr);
    assert!(
        !probe.exists(),
        "an unrepaired read must not write the probe stamp"
    );
    let second = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "two", "--no-refresh", "--db", db.as_str()],
    );
    assert!(
        second.stderr.contains("Stale graph:"),
        "the follow-up read lost its banner: {}",
        second.stderr
    );
}

// --- Multi-repo workspace scoping ------------------------------------------------

/// A registered workspace holding the fixture repo and a nested `sub` repo,
/// built whole into its central store: `(fixture, sub repo, store)`.
fn nested_workspace(tag: &str) -> (Fixture, PathBuf, String) {
    let fx = Fixture::new(tag);
    let sub = fx.ws.join("sub");
    std::fs::create_dir_all(sub.join(".git")).expect("nested repo marker");
    std::fs::write(sub.join("mod.py"), "def sub_fn():\n    return 2\n").expect("source");
    register(&fx);
    let store = central_store(&fx.home, &fx.ws);
    let whole = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["build", "--workspace", fx.ws.to_str().expect("utf8")],
    );
    assert!(whole.ok(), "{}{}", whole.stdout, whole.stderr);
    assert_eq!(
        column(&store, "SELECT repo_id FROM files ORDER BY repo_id"),
        ["repo", "sub"],
        "the workspace store holds both repos"
    );
    (fx, sub, store)
}

#[test]
fn build_from_a_nested_repo_keeps_the_whole_workspace_store() {
    let (fx, sub, store) = nested_workspace("x18-build");

    // No --workspace from the nested repo: still the whole workspace.
    let nested = cli(&fx.home, Some(&sub), &[], &["build"]);
    assert!(nested.ok(), "{}{}", nested.stdout, nested.stderr);
    let kept = cli(
        &fx.home,
        Some(&sub),
        &[],
        &["def", "one", "--no-refresh", "--db", &store],
    );
    assert!(
        kept.ok(),
        "a build from a nested repo replaced the workspace store: {}{}",
        kept.stdout,
        kept.stderr
    );
}

#[test]
fn update_from_inside_a_repo_covers_the_whole_workspace() {
    let (fx, sub, _store) = nested_workspace("x18-update");

    // A size-visible edit in the sibling repo: stat drift does not depend on
    // the clock resolution.
    std::fs::write(sub.join("mod.py"), "def sub_fn():\n    return 30\n").expect("edit");
    let update = cli(&fx.home, Some(&fx.repo), &[], &["update"]);
    assert!(
        update.stdout.contains("reindexed 1 files") && update.stdout.contains("2 repos"),
        "update scoped the cwd repo only: {}{}",
        update.stdout,
        update.stderr
    );
}

// --- update --file workspace resolution ------------------------------------------

fn update_file(fx: &Fixture, workspace: &str, cwd: Option<&Path>) -> Run {
    let file = fx.repo.join("mod.py");
    let file = file.to_str().expect("utf8 file");
    cli(
        &fx.home,
        cwd,
        &[],
        &[
            "update",
            "--file",
            file,
            "--workspace",
            workspace,
            "--db",
            &fx.db,
        ],
    )
}

#[test]
fn update_file_resolves_a_workspace_given_as_dot() {
    let fx = Fixture::new("update-dot");
    build(&fx, CALLER);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("edit");
    let run = update_file(&fx, ".", Some(&fx.ws));
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("Reindexed mod.py"), "{}", run.stdout);
    let found = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "three", "--no-refresh", "--db", &fx.db],
    );
    assert!(found.ok(), "{}{}", found.stdout, found.stderr);
}

#[cfg(unix)]
#[test]
fn update_file_resolves_a_workspace_reached_through_a_symlink() {
    let fx = Fixture::new("update-link");
    build(&fx, CALLER);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("edit");
    let link = fx.home.join("link");
    std::os::unix::fs::symlink(&fx.ws, &link).expect("symlink");
    let run = update_file(&fx, link.to_str().expect("utf8 link"), None);
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    assert!(run.stdout.contains("Reindexed mod.py"), "{}", run.stdout);
}

// --- No-create read paths and JSON empty-array responses -------------------------

#[test]
fn read_commands_never_create_the_store() {
    let fx = Fixture::new("no-create");
    let missing = fx.home.join("fresh").join("new.kg");
    // The directory exists, so nothing but the CLI stands in the way of a create.
    std::fs::create_dir_all(missing.parent().expect("parent")).expect("store dir");
    let db = missing.to_str().expect("utf8").to_string();
    let commands: &[&[&str]] = &[
        &["def", "one"],
        &["callers", "one"],
        &["callees", "one"],
        &["search", "one"],
        &["impact", "one"],
        &["deps", "repo"],
        &["grep", "one"],
        &["map"],
        &["blast"],
        &["review", "--pre-submit"],
        &["tree", "repo"],
        &["path", "--from", "one", "--to", "two"],
        &["taint", "--from", "cli", "--to", "sql"],
        &["ask", "where is one"],
        &["semantic", "one"],
        &["stats"],
        &["viz", "--symbol", "one"],
        &["rationale"],
        &["dataflow", "lookup", "one"],
    ];
    for base in commands {
        let mut args: Vec<&str> = base.to_vec();
        args.extend(["--db", &db]);
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert!(!missing.exists(), "{base:?}: the read created the store");
        assert!(
            run.stderr.contains(&format!("no graph DB at {db}")),
            "{base:?}: {}{}",
            run.stdout,
            run.stderr
        );
        assert_eq!(run.code, Some(1), "{base:?}");
    }
    let context = cli(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_DB", &db)],
        &["context", "mod.py"],
    );
    assert!(!missing.exists(), "context created the store");
    assert!(
        context.stderr.contains(&format!("no graph DB at {db}")),
        "{}",
        context.stderr
    );
    assert!(
        sidecars(&missing).is_empty(),
        "a read left files behind: {:?}",
        sidecars(&missing)
    );
}

#[test]
fn init_rebuilds_a_store_that_holds_no_symbols() {
    let fx = Fixture::new("x5-init");
    register(&fx);
    let store = central_store(&fx.home, &fx.ws);
    // An empty store: schema, no graph.
    drop(cairn_store::schema::open_initialized(Path::new(&store)).expect("seed empty store"));
    let init = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["init", "--workspace", fx.ws.to_str().expect("utf8")],
    );
    assert!(init.ok(), "{}{}", init.stdout, init.stderr);
    let found = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "one", "--no-refresh", "--db", &store],
    );
    assert!(
        found.ok(),
        "init skipped the first build over an empty store: {}{}",
        found.stdout,
        found.stderr
    );
}

#[test]
fn json_no_match_prints_an_empty_array() {
    let fx = Fixture::new("json-empty");
    build(&fx, CALLER);
    for args in [
        vec!["def", "--json", "no_such_symbol", "--db", fx.db.as_str()],
        vec![
            "callers",
            "--json",
            "no_such_symbol",
            "--db",
            fx.db.as_str(),
        ],
        vec![
            "callees",
            "--json",
            "no_such_symbol",
            "--db",
            fx.db.as_str(),
        ],
        vec!["search", "--json", "no_such*", "--db", fx.db.as_str()],
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        let parsed: serde_json::Value = serde_json::from_str(run.stdout.trim())
            .unwrap_or_else(|e| panic!("{args:?}: invalid json {:?}: {e}", run.stdout));
        assert_eq!(
            parsed,
            serde_json::json!([]),
            "{args:?}: stdout must carry an empty JSON array"
        );
        assert_eq!(run.code, Some(1), "{args:?}");
    }
}

// --- Tree and path refresh flags -------------------------------------------------

#[test]
fn tree_and_path_take_the_refresh_flags_and_run_the_probe() {
    let fx = Fixture::new("tree-path-refresh");
    let db = build_central(&fx, CALLER);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("drift");

    let tree = cli(&fx.home, Some(&fx.ws), &[], &["tree", "repo", "--db", &db]);
    assert!(tree.ok(), "{}{}", tree.stdout, tree.stderr);
    let repaired = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "three", "--no-refresh", "--db", &db],
    );
    assert!(
        repaired.ok(),
        "tree answered without probing drift: {}{}",
        repaired.stdout,
        repaired.stderr
    );

    let path = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "path",
            "--from",
            "one",
            "--to",
            "two",
            "--no-refresh",
            "--db",
            &db,
        ],
    );
    assert_ne!(
        path.code,
        Some(2),
        "--no-refresh is not a path flag: {}",
        path.stderr
    );
}

#[test]
fn tree_under_read_only_opens_without_creating_the_store() {
    let fx = Fixture::new("s4-01-ro");
    let missing = fx.home.join("fresh").join("new.kg");
    std::fs::create_dir_all(missing.parent().expect("parent")).expect("store dir");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_READ_ONLY", "1")],
        &["tree", "repo", "--db", missing.to_str().expect("utf8")],
    );
    assert!(
        !missing.exists(),
        "read-only tree created the store: {}",
        run.stderr
    );
    assert!(!run.ok());
}

// --- Workspace init and checkpoint -----------------------------------------------

#[test]
fn init_refuses_a_missing_workspace_directory() {
    let fx = Fixture::new("init-missing");
    let missing = fx.home.join("no-such-workspace");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["init", "--workspace", missing.to_str().expect("utf8")],
    );
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("workspace directory not found"),
        "{}",
        run.stderr
    );
    assert!(
        !fx.home.join("workspaces.json").exists(),
        "init registered a workspace that does not exist"
    );
}

#[test]
fn checkpoint_fails_on_a_non_wal_database() {
    let fx = Fixture::new("checkpoint-wal");
    let plain = fx.home.join("plain.kg");
    drop(
        rusqlite::Connection::open(&plain)
            .expect("plain db")
            .execute_batch("CREATE TABLE t (x TEXT)"),
    );
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["checkpoint", "--db", plain.to_str().expect("utf8")],
    );
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(run.stderr.contains("not in WAL mode"), "{}", run.stderr);
}

#[test]
fn checkpoint_fails_when_the_store_is_busy() {
    let fx = Fixture::new("checkpoint-busy");
    build(&fx, CALLER);
    // A reader parked on an older snapshot while a writer appends WAL frames
    // blocks the WAL truncation.
    let reader = rusqlite::Connection::open(&fx.db).expect("open store");
    reader.execute_batch("BEGIN").expect("begin");
    let _: i64 = reader
        .query_row("SELECT COUNT(*) FROM symbols", [], |row| row.get(0))
        .expect("read snapshot");
    rusqlite::Connection::open(&fx.db)
        .expect("writer")
        .execute(
            "INSERT INTO build_runs (kind, started_at) VALUES ('probe', 1.0)",
            [],
        )
        .expect("append a WAL frame");
    let run = cli(&fx.home, Some(&fx.ws), &[], &["checkpoint", "--db", &fx.db]);
    reader.execute_batch("ROLLBACK").expect("release");
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(run.stderr.contains("busy"), "{}", run.stderr);
}

// --- Lookup validation and exit codes --------------------------------------------

#[test]
fn blank_symbol_is_a_usage_error() {
    let fx = Fixture::new("blank-sym");
    build(&fx, CALLER);
    for args in [
        vec!["def", "", "--db", fx.db.as_str()],
        vec!["callers", "  ", "--db", fx.db.as_str()],
        vec!["callees", "", "--json", "--db", fx.db.as_str()],
        vec!["search", "", "--db", fx.db.as_str()],
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_eq!(run.code, Some(2), "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
    }
}

#[test]
fn path_reports_negatives_on_stderr_with_exit_1() {
    let fx = Fixture::new("path-neg");
    // Names that are not substrings of one another: endpoint patterns match substrings.
    build(
        &fx,
        "def alpha():\n    return 1\n\n\ndef beta():\n    return 2\n",
    );
    for (args, needle) in [
        (
            vec![
                "path",
                "--from",
                "nope",
                "--to",
                "alpha",
                "--db",
                fx.db.as_str(),
            ],
            "no symbols match from pattern 'nope'",
        ),
        (
            vec![
                "path",
                "--from",
                "alpha",
                "--to",
                "beta",
                "--db",
                fx.db.as_str(),
            ],
            "no path within",
        ),
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_eq!(run.code, Some(1), "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert!(run.stderr.contains(needle), "{args:?}: {}", run.stderr);
    }
}

// --- Build registration and retired flags ----------------------------------------

#[test]
fn build_registers_only_default_store_builds() {
    let fx = Fixture::new("build-reg");
    build(&fx, CALLER);
    assert!(
        !fx.home.join("workspaces.json").exists(),
        "a custom --db build must not register the workspace"
    );

    let _db = build_central(&fx, CALLER);
    let list = cli(&fx.home, Some(&fx.ws), &[], &["config", "--list"]);
    assert!(list.ok(), "{}{}", list.stdout, list.stderr);
    assert!(
        list.stdout.contains(fx.ws.to_str().expect("utf8")),
        "default-store build left the workspace unregistered: {}",
        list.stdout
    );
}

#[test]
fn verbose_is_not_a_flag() {
    let fx = Fixture::new("no-verbose");
    let short = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "build",
            "-v",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
    );
    assert_eq!(short.code, Some(2), "{}{}", short.stdout, short.stderr);
    let global = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["--verbose", "def", "one", "--db", &fx.db],
    );
    assert_eq!(global.code, Some(2), "{}{}", global.stdout, global.stderr);
}

// --- Config, init env overrides, and federation ----------------------------------

#[test]
fn init_honours_the_store_env_overrides() {
    let fx = Fixture::new("init-env");
    let db = fx.ws.join("env.kg");
    let knowledge = fx.ws.join("env-knowledge");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[
            ("CAIRN_DB", db.to_str().expect("utf8")),
            ("CAIRN_KNOWLEDGE", knowledge.to_str().expect("utf8")),
        ],
        &["init", "--workspace", fx.ws.to_str().expect("utf8")],
    );
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    assert!(db.is_file(), "init ignored CAIRN_DB: {}", run.stdout);
    assert!(knowledge.is_dir(), "init ignored CAIRN_KNOWLEDGE");
    let found = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "def",
            "one",
            "--no-refresh",
            "--db",
            db.to_str().expect("utf8"),
        ],
    );
    assert!(found.ok(), "{}{}", found.stdout, found.stderr);
}

#[test]
fn init_records_its_first_build() {
    let fx = Fixture::new("init-run");
    // build_runs rows are telemetry: they exist only with telemetry on.
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_TELEMETRY", "on")],
        &["init", "--workspace", fx.ws.to_str().expect("utf8")],
    );
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    assert!(
        column(
            &central_store(&fx.home, &fx.ws),
            "SELECT kind FROM build_runs"
        )
        .iter()
        .any(|kind| kind == "build"),
        "init's build left no build_runs row"
    );
}

#[test]
fn config_validates_cairn_json_before_printing() {
    let fx = Fixture::new("config-json");
    std::fs::write(fx.ws.join("cairn.json"), r#"{"exclude": "build"}"#).expect("config");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_WORKSPACE", fx.ws.to_str().expect("utf8"))],
        &["config"],
    );
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stdout.is_empty(),
        "config printed half its report before failing: {}",
        run.stdout
    );
}

#[test]
fn config_rejects_combined_output_modes() {
    let fx = Fixture::new("config-modes");
    for args in [
        vec!["config", "--json", "--db"],
        vec!["config", "--list", "--mcp-config"],
        vec!["config", "--db", "--mcp-config", "--json"],
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_eq!(run.code, Some(2), "{args:?}: {}{}", run.stdout, run.stderr);
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
    }
}

#[test]
fn init_regenerates_an_empty_api_key() {
    let fx = Fixture::new("init-key");
    let key = fx.home.join("mcp-api-key");
    std::fs::write(&key, "").expect("empty key");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "init",
            "--no-build",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
        ],
    );
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    let text = std::fs::read_to_string(&key).expect("key");
    assert_eq!(
        text.trim().len(),
        43,
        "the empty key was not regenerated: {text:?}"
    );
}

#[test]
fn shared_embed_is_not_a_flag() {
    let fx = Fixture::new("no-shared-embed");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["federated-search", "one", "--shared-embed"],
    );
    assert_eq!(run.code, Some(2), "{}{}", run.stdout, run.stderr);
}

#[test]
fn federated_search_names_an_unreadable_registry() {
    let fx = Fixture::new("bad-registry");
    std::fs::write(fx.home.join("workspaces.json"), "{ truncated").expect("registry");
    let run = cli(&fx.home, Some(&fx.ws), &[], &["federated-search", "one"]);
    assert_eq!(run.code, Some(1), "{}{}", run.stdout, run.stderr);
    assert!(
        run.stderr.contains("not a parseable workspace registry"),
        "a corrupt registry reads as an empty one: {}",
        run.stderr
    );
}

#[test]
fn federated_search_fails_when_no_store_was_searched() {
    let fx = Fixture::new("fed-zero");
    let db = build_central(&fx, CALLER);
    // A store that carries embeddings needs the backend; under an unavailable
    // one it is dropped, and a run that searched no store is a failure.
    let embedded = cli(&fx.home, Some(&fx.ws), &[], &["embed", "--db", &db]);
    assert!(embedded.ok(), "{}", embedded.report());
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_TELEMETRY", "on"), ("CAIRN_EMBED_BACKEND", "server")],
        &["federated-search", "one", "--json"],
    );
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert_eq!(
        column(
            &db,
            "SELECT status FROM tool_metrics WHERE tool_name = 'federated-search'"
        ),
        ["error"],
        "a run that searched no store is recorded as a failure"
    );
    let ws = fx.ws.to_str().expect("utf8 ws");
    let parsed: serde_json::Value = serde_json::from_str(run.stdout.trim()).expect("json");
    assert_eq!(parsed["dropped"], serde_json::json!([ws]), "{parsed}");
    assert_eq!(parsed["states"][ws], "error", "{parsed}");
    assert_eq!(
        parsed["errors"][ws], "embedding backend unavailable",
        "{parsed}"
    );
    assert!(
        run.stderr.contains("No store could be searched."),
        "the JSON mode still names the failure on stderr: {}",
        run.report()
    );
}

#[test]
fn ask_all_repos_fails_when_no_store_answers() {
    let fx = Fixture::new("ask-all");
    let none = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["ask", "--all-repos", "where is one"],
    );
    assert_eq!(none.code, Some(1), "{}{}", none.stdout, none.stderr);
    assert!(none.stdout.is_empty(), "{}", none.stdout);

    register(&fx);
    let unindexed = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["ask", "--all-repos", "--json", "where is one"],
    );
    assert_eq!(
        unindexed.code,
        Some(1),
        "{}{}",
        unindexed.stdout,
        unindexed.stderr
    );
    let parsed: serde_json::Value = serde_json::from_str(unindexed.stdout.trim()).expect("json");
    assert_eq!(
        parsed["answers"].as_object().map(|answers| answers.len()),
        Some(0),
        "{}",
        unindexed.stdout
    );
}

// --- Semantic, viz, read-only guards, and SIGPIPE --------------------------------

#[test]
fn semantic_rejects_a_blank_query_and_a_bad_threshold() {
    let fx = Fixture::new("semantic-args");
    build(&fx, CALLER);
    for args in [
        vec!["semantic", "", "--db", fx.db.as_str()],
        vec!["semantic", "   ", "--db", fx.db.as_str()],
        vec!["semantic", "one", "--threshold=nan", "--db", fx.db.as_str()],
        vec!["semantic", "one", "--threshold=inf", "--db", fx.db.as_str()],
        vec![
            "semantic",
            "one",
            "--threshold=-0.1",
            "--db",
            fx.db.as_str(),
        ],
        vec!["semantic", "one", "--threshold=1.5", "--db", fx.db.as_str()],
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_eq!(run.code, Some(2), "{args:?}: {}{}", run.stdout, run.stderr);
    }
    for threshold in ["0", "1", "0.3"] {
        let args = ["semantic", "one", "--threshold", threshold, "--db", &fx.db];
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_ne!(
            run.code,
            Some(2),
            "--threshold {threshold} must parse: {}",
            run.stderr
        );
    }
}

#[test]
fn viz_reports_an_unknown_symbol_and_requires_symbol_flag() {
    let fx = Fixture::new("viz-sym");
    build(&fx, CALLER);
    let known = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["viz", "--symbol", "one", "--db", &fx.db],
    );
    assert!(known.ok(), "{}{}", known.stdout, known.stderr);
    for (args, expected_code) in [
        (
            vec!["viz", "--symbol", "no_such_symbol", "--db", fx.db.as_str()],
            1,
        ),
        (vec!["viz", "--db", fx.db.as_str()], 2),
    ] {
        let run = cli(&fx.home, Some(&fx.ws), &[], &args);
        assert_eq!(
            run.code,
            Some(expected_code),
            "{args:?}: {}{}",
            run.stdout,
            run.stderr
        );
        assert!(run.stdout.is_empty(), "{args:?}: {}", run.stdout);
        assert!(!run.stderr.trim().is_empty(), "{args:?}");
    }
}

#[test]
fn read_only_accepts_the_on_spelling() {
    let fx = Fixture::new("ro-on");
    let db = build_central(&fx, CALLER);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("drift");
    let env = [("CAIRN_READ_ONLY", "on")];
    let run = cli(&fx.home, Some(&fx.ws), &env, &["def", "one", "--db", &db]);
    assert!(run.ok(), "{}{}", run.stdout, run.stderr);
    let repaired = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "three", "--no-refresh", "--db", &db],
    );
    assert!(
        !repaired.ok(),
        "CAIRN_READ_ONLY=on let the read repair the store: {}",
        repaired.stdout
    );
}

#[test]
fn blast_under_read_only_does_not_repair_drift() {
    let fx = Fixture::new("blast-ro");
    let db = build_central(&fx, CALLER);
    git(&fx.repo, &["init", "-q"]);
    git(&fx.repo, &["add", "-A"]);
    git(&fx.repo, &["commit", "-qm", "base"]);
    std::fs::write(fx.repo.join("mod.py"), DRIFTED).expect("drift");

    let env = [("CAIRN_READ_ONLY", "1")];
    let run = cli(&fx.home, Some(&fx.ws), &env, &["blast", "--db", &db]);
    assert!(
        run.stderr.contains("Stale graph:") || run.stdout.contains("Stale graph:"),
        "no stale banner under CAIRN_READ_ONLY: {}{}",
        run.stdout,
        run.stderr
    );
    let still_stale = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["def", "three", "--no-refresh", "--db", &db],
    );
    assert!(
        !still_stale.ok(),
        "blast repaired the store under CAIRN_READ_ONLY: {}",
        still_stale.stdout
    );
}

#[test]
fn an_unregistered_db_is_not_repaired_against_the_cwd_workspace() {
    let a = Fixture::new("unreg-a");
    build(&a, "def a_fn():\n    return 1\n");
    let b = Fixture::new("unreg-b");
    std::fs::remove_file(b.repo.join("mod.py")).expect("clear fixture source");
    std::fs::write(b.repo.join("b.py"), "def b_fn():\n    return 2\n").expect("source");

    for env in [&[][..], &[("CAIRN_DB", a.db.as_str())][..]] {
        let run = cli(&b.home, Some(&b.ws), env, &["def", "b_fn", "--db", &a.db]);
        assert_eq!(
            column(&a.db, "SELECT path FROM files ORDER BY path"),
            ["mod.py"],
            "a read grafted the cwd workspace into the unregistered store: {}{}",
            run.stdout,
            run.stderr
        );
        assert!(
            run.stderr.contains("Stale graph:"),
            "the skipped repair must leave its banner: {}",
            run.stderr
        );
    }
}

#[cfg(unix)]
#[test]
fn a_closed_pipe_ends_the_process_by_signal_not_a_panic() {
    let fx = Fixture::new("sigpipe");
    // One rationale record per NOTE comment, printed uncapped by `rationale`.
    let mut source = String::new();
    for i in 0..4000 {
        source.push_str(&format!(
            "def f{i}():\n    # NOTE: reason {i}\n    return {i}\n\n"
        ));
    }
    std::fs::write(fx.repo.join("big.py"), source).expect("source");
    build(&fx, CALLER);
    let args = ["rationale", "--json", "--db", fx.db.as_str()];
    // The output must overflow the pipe buffer, or the child could finish
    // before the read end closes and the run would prove nothing.
    let reference = cli(&fx.home, Some(&fx.ws), &[], &args);
    assert!(
        reference.stdout.len() > 65536,
        "the output must overflow a pipe buffer: {}",
        reference.stdout.len()
    );

    let mut child = command(&fx.home, Some(&fx.ws), &[], &args)
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .expect("spawn cairn");
    drop(child.stdout.take());
    let status = child.wait().expect("wait");
    assert!(
        status.code().is_none(),
        "a closed pipe must end the process by SIGPIPE, got {:?}",
        status.code()
    );
}

// --- Empty build refusal, update --file filters, import-scip, and graph notes ---

#[test]
fn empty_workspace_build_fails_without_writing_a_store() {
    let fx = Fixture::new("empty-build");
    std::fs::remove_file(fx.repo.join("mod.py")).expect("clear fixture source");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "build",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
    );
    assert_eq!(run.code, Some(1), "{}", run.report());
    assert!(
        run.stderr.contains("no source files found"),
        "{}",
        run.stderr
    );
    assert!(
        !Path::new(&fx.db).exists(),
        "empty build must not write a store file"
    );
}

#[test]
fn update_file_reports_excluded_and_ignores_foreign_paths() {
    let fx = Fixture::new("update-filters");
    std::fs::write(fx.repo.join("cairn.json"), r#"{"exclude": ["ignored/"]}"#).expect("config");
    build(&fx, CALLER);

    let ignored = fx.repo.join("ignored").join("skip.py");
    std::fs::create_dir_all(ignored.parent().expect("parent")).expect("mkdir");
    std::fs::write(&ignored, "def skipped():\n    return 0\n").expect("write");
    let excluded = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "update",
            "--file",
            ignored.to_str().expect("utf8"),
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
    );
    assert!(excluded.ok(), "{}", excluded.report());
    assert!(
        excluded.stdout.contains("Skipped (excluded)"),
        "{}",
        excluded.report()
    );

    let foreign = fx.home.join("outside.py");
    std::fs::write(&foreign, "def outside():\n    return 0\n").expect("write");
    let quiet = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &[
            "update",
            "--file",
            foreign.to_str().expect("utf8"),
            "--workspace",
            fx.ws.to_str().expect("utf8"),
            "--db",
            &fx.db,
        ],
    );
    assert!(quiet.ok(), "{}", quiet.report());
    assert!(quiet.stdout.is_empty(), "{}", quiet.report());
    assert!(quiet.stderr.is_empty(), "{}", quiet.report());
}

#[test]
fn import_scip_resolves_registered_workspace_from_nested_repo() {
    let fx = Fixture::new("scip-ws");
    let pkg = fx.repo.join("pkg");
    std::fs::create_dir_all(&pkg).expect("pkg");
    std::fs::write(
        pkg.join("util.py"),
        "\ndef add(a, b):\n    return a + b\n\n\ndef helper():\n    return add(1, 2)\n",
    )
    .expect("util.py");
    std::fs::write(
        pkg.join("app.py"),
        "\n\n\ndef main():\n    return 1\n\n\nclass Klass:\n    def method(self):\n        pass\n",
    )
    .expect("app.py");
    let sub = fx.ws.join("sub");
    std::fs::create_dir_all(sub.join(".git")).expect("sub git");
    std::fs::write(sub.join("other.py"), "def other():\n    return 0\n").expect("other.py");
    let db = build_central(&fx, CALLER);

    let scip = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../cairn-build/tests/fixtures/scip/sample.scip");
    let run = cli(
        &fx.home,
        Some(&sub),
        &[],
        &[
            "import-scip",
            scip.to_str().expect("utf8 scip"),
            "--db",
            &db,
        ],
    );
    assert!(run.ok(), "{}", run.report());
}

#[test]
fn impact_reports_substring_seeds_and_deps_warns_unknown_repos() {
    let fx = Fixture::new("graph-notes");
    build(
        &fx,
        "def helper_alpha():\n    return 1\n\n\ndef caller():\n    return helper_alpha()\n",
    );
    let impact_text = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["impact", "alpha", "--db", &fx.db],
    );
    assert!(impact_text.ok(), "{}", impact_text.report());
    assert!(
        impact_text.stderr.contains("helper_alpha"),
        "expected substring seed note on stderr: {}",
        impact_text.report()
    );
    let impact_json = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["impact", "alpha", "--json", "--db", &fx.db],
    );
    assert!(impact_json.ok(), "{}", impact_json.report());
    let parsed: serde_json::Value =
        serde_json::from_str(impact_json.stdout.trim()).expect("impact json");
    assert_eq!(parsed["seeds"], serde_json::json!(["helper_alpha"]));

    let deps = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["deps", "no_such_repo", "--db", &fx.db],
    );
    assert!(
        deps.stderr.contains("no_such_repo"),
        "expected unknown repo note on stderr: {}",
        deps.report()
    );
}
