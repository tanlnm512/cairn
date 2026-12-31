use std::path::{Path, PathBuf};
use std::process::ExitCode;

use serde_json::{Value, json};

use super::metrics::{civil_from_days, epoch_to_display, format_tokens_table, render_table};
use super::report::{privacy, redact_paths, report_resolution};
use super::sync::{SyncArgs, run_sync};
use super::uninstall::{
    ConfirmAnswer, cairn_home_raw, remove_daemon_files, validate_cairn_home_for_full_removal,
};
use super::upgrade::{
    INSTALL_MANIFEST, InstallChannel, create_unique_temp_dir, daemon_is_live, detect_channel_at,
    is_up_to_date, unpin_install_manifest, upgrade_for_channel, upgrade_manual_hint_lines,
};

#[test]
fn render_table_matches_rich_non_tty_shape() {
    let expected = "   Build runs    \n\
                    ┏━━━━━━━┳━━━━━━━┓\n\
                    ┃ kind  ┃ count ┃\n\
                    ┡━━━━━━━╇━━━━━━━┩\n\
                    │ build │     1 │\n\
                    └───────┴───────┘";
    assert_eq!(
        render_table(
            Some("Build runs"),
            &["kind", "count"],
            &[vec!["build".to_string(), "1".to_string()]],
        ),
        expected
    );
    let untitled = "┏━━━━━━━┳━━━━━━━┓\n\
                    ┃ site  ┃ count ┃\n\
                    ┡━━━━━━━╇━━━━━━━┩\n\
                    │ alpha │     2 │\n\
                    └───────┴───────┘";
    assert_eq!(
        render_table(
            None,
            &["site", "count"],
            &[vec!["alpha".into(), "2".into()]]
        ),
        untitled
    );
}

#[test]
fn civil_from_days_matches_known_dates() {
    assert_eq!(civil_from_days(0), (1970, 1, 1));
    assert_eq!(civil_from_days(19_000), (2022, 1, 8));
    assert_eq!(epoch_to_display(1_761_704_899.844), "2025-10-29 02:28:19");
}

#[test]
fn format_tokens_table_handles_empty_and_entries() {
    assert!(format_tokens_table(&json!({"entries": [], "token_mode": "chars/4"})).is_none());
    let rendered = format_tokens_table(&json!({
        "token_mode": "chars/4",
        "entries": [{
            "tool_name": "explore",
            "calls": 3,
            "est_req_tokens": 120,
            "est_resp_tokens": 2400,
            "total_tokens": 2520,
            "mean_tokens": 840,
            "truncated_calls": 1
        }]
    }))
    .expect("rendered table");
    assert!(rendered.contains("Token usage (chars/4)"));
    for col in [
        "tool",
        "calls",
        "req tok",
        "resp tok",
        "total tok",
        "mean tok",
        "trunc",
        "explore",
        "2,520",
    ] {
        assert!(rendered.contains(col), "missing {col} in:\n{rendered}");
    }
}

#[test]
fn redact_paths_collapses_absolute_paths() {
    assert_eq!(
        redact_paths("store not found at /tmp/xyz/missing.kg -- run"),
        "store not found at [PATH]/missing.kg -- run"
    );
    assert_eq!(redact_paths("see ~/notes/todo.txt"), "see [PATH]/todo.txt");
    assert_eq!(
        redact_paths("relative paths/data.yml stay"),
        "relative paths/data.yml stay"
    );
    assert_eq!(redact_paths("https://host/p/a"), "https://host/p/a");
    assert_eq!(redact_paths("a/b/c and /x/y"), "a/b/c and [PATH]/y");
    assert_eq!(redact_paths("at /tmp/x/ end"), "at [PATH] end");
}

#[test]
fn privacy_strip_redacts_secrets() {
    assert_eq!(
        privacy::strip_private_data(
            "token = 'ghp_ABCDEFGHIJKLMNOPQRSTUVWXYZ012345' and <private>x</private>"
        ),
        "[REDACTED_SECRET] and [REDACTED]"
    );
    assert_eq!(
        privacy::strip_private_data("https://user:pass@example.com/"),
        "https://[REDACTED_SECRET]@example.com/"
    );
}

fn temp_dir(tag: &str) -> PathBuf {
    std::env::temp_dir().join(format!(
        "cairn-{tag}-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ))
}

#[test]
fn confirm_answer_maps_lines_and_eof() {
    use ConfirmAnswer as Answer;
    assert_eq!(ConfirmAnswer::from_line(Some("y\n")), Answer::Yes);
    assert_eq!(ConfirmAnswer::from_line(Some("YES\n")), Answer::Yes);
    assert_eq!(ConfirmAnswer::from_line(Some("1\n")), Answer::Yes);
    assert_eq!(ConfirmAnswer::from_line(Some("on\n")), Answer::Yes);
    assert_eq!(ConfirmAnswer::from_line(Some("n\n")), Answer::No);
    assert_eq!(ConfirmAnswer::from_line(Some("no\n")), Answer::No);
    assert_eq!(ConfirmAnswer::from_line(Some("\n")), Answer::No);
    assert_eq!(ConfirmAnswer::from_line(Some("")), Answer::Eof);
    assert_eq!(ConfirmAnswer::from_line(None), Answer::Eof);
}

/// SCIP imports write resolution='external' rows: the report's per-language
/// totals must count them or they contradict `cairn status --details`.
#[test]
fn report_resolution_counts_external_edges() {
    let dir = temp_dir("report-external");
    std::fs::create_dir_all(&dir).expect("dir");
    let conn = cairn_store::schema::open_initialized(&dir.join("report.kg")).expect("store");
    conn.execute_batch(
        "INSERT INTO repos (id, name, path) VALUES ('r', 'r', '.');
             INSERT INTO files (id, repo_id, path, language) \
             VALUES ('f', 'r', 'pkg/app.py', 'python');
             INSERT INTO symbols (id, file_id, name, kind) \
             VALUES ('s', 'f', 'main', 'function');
             INSERT INTO edges (id, source_id, target_id, target_name, kind, resolution, line, column) VALUES
                 ('e1', 's', 's',   'add', 'calls',      'exact',     1, 0),
                 ('e2', 's', NULL, 'np',  'references', 'unresolved', 2, 0),
                 ('e3', 's', NULL, 'np',  'references', 'external',   3, 0);
             UPDATE edges SET resolution_basis = 'same_repo' WHERE id = 'e1';",
    )
    .expect("seed");
    let resolution = report_resolution(Some(&conn));
    let python = &resolution["python"];
    assert_eq!(python["exact"], json!(1));
    assert_eq!(python["exact_name_only"], json!(1));
    assert_eq!(python["unresolved"], json!(1));
    assert_eq!(python["external"], json!(1), "{resolution}");
    assert_eq!(python["total"], json!(3));
    let _ = std::fs::remove_dir_all(&dir);
}

/// A sync over a store whose closure was built must rebuild it: a stale
/// closure row cannot survive the reindex, or downstream ancestor and
/// impact queries read pre-edit topology.
#[test]
fn sync_rebuilds_a_built_closure_after_reindex() {
    use cairn_build::builder::build_graph;
    use rusqlite::Connection;

    let _env = crate::test_env::EnvScope::new("sync-closure");
    let root = temp_dir("sync-closure");
    let repo = root.join("gitrepo");
    std::fs::create_dir_all(&repo).expect("repo dir");
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo)
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .env("GIT_CONFIG_GLOBAL", "")
            .env("GIT_AUTHOR_NAME", "t")
            .env("GIT_AUTHOR_EMAIL", "t@example.com")
            .env("GIT_COMMITTER_NAME", "t")
            .env("GIT_COMMITTER_EMAIL", "t@example.com")
            .status()
            .expect("run git");
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    std::fs::write(
        repo.join("a.py"),
        "def alpha():\n    return beta()\n\n\ndef beta():\n    return 1\n",
    )
    .expect("a");
    git(&["add", "."]);
    git(&["commit", "-qm", "first"]);
    let db = root.join("store.kg").to_string_lossy().into_owned();
    build_graph(repo.to_str().expect("ws"), &db, None, Some(1)).expect("build");
    {
        let mut conn = Connection::open(&db).expect("open");
        cairn_build::closure::build_transitive_closure(&mut conn, 4).expect("closure");
        conn.execute(
            "INSERT INTO transitive_edges (source_id, target_name, target_id, distance) \
             VALUES ('stale-source', 'stale-name', 'stale-target', 1)",
            [],
        )
        .expect("seed stale row");
    }
    std::fs::write(
        repo.join("a.py"),
        "def alpha_two():\n    return beta()\n\n\ndef beta():\n    return 1\n",
    )
    .expect("edit");

    let code = run_sync(SyncArgs {
        repo: None,
        file_path: None,
        diff_ref: None,
        workspace: Some(repo.to_string_lossy().into_owned()),
        db: Some(db.clone()),
        knowledge: None,
        no_decay: true,
    });
    assert_eq!(code, ExitCode::SUCCESS);

    let conn = Connection::open(&db).expect("reopen");
    let stale: i64 = conn
        .query_row(
            "SELECT COUNT(*) FROM transitive_edges WHERE source_id = 'stale-source'",
            [],
            |row| row.get(0),
        )
        .expect("count stale");
    assert_eq!(stale, 0, "the stale closure row survived the sync");
    let rows: i64 = conn
        .query_row("SELECT COUNT(*) FROM transitive_edges", [], |row| {
            row.get(0)
        })
        .expect("count closure");
    assert!(rows > 0, "closure rebuild produced no rows");
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn upgrade_version_compare_orders_and_prefixes() {
    assert!(is_up_to_date("0.25.2", "0.25.2"));
    assert!(!is_up_to_date("0.25.1", "0.25.2"));
    assert!(is_up_to_date("0.26.0", "0.25.2"));
    assert!(is_up_to_date("v0.25.2", "0.25.2"));
    assert!(is_up_to_date("0.25.2-dev", "0.25.2"));
    assert!(!is_up_to_date("0.9", "0.25.2"));
}

#[test]
fn upgrade_detects_installer_manifest() {
    let dir = temp_dir("upgrade-installer");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(
        bin.join(INSTALL_MANIFEST),
        r#"{"channel":"install.sh","mode":"release","version":"0.25.0","install_dir":"/opt/cairn/bin","pinned":false}"#,
    )
    .unwrap();
    let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
    assert_eq!(channel.name(), "installer");
    assert!(matches!(
        channel,
        InstallChannel::Installer { ref install_dir, pinned: false, .. }
            if install_dir == "/opt/cairn/bin"
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade_detects_uv_pipx_and_venv_markers() {
    let dir = temp_dir("upgrade-venv");
    for (name, marker) in [("uv", "uv-receipt.json"), ("pipx", "pipx_metadata.json")] {
        let venv = dir.join(name);
        let bin = venv.join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(venv.join("pyvenv.cfg"), "").unwrap();
        std::fs::write(venv.join(marker), "").unwrap();
        let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
        assert_eq!(channel.name(), name);
    }
    let plain = dir.join("plain");
    let (bin_name, py_name): (&str, &str) = if cfg!(windows) {
        ("Scripts", "python.exe")
    } else {
        ("bin", "python3")
    };
    let bin = plain.join(bin_name);
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(plain.join("pyvenv.cfg"), "").unwrap();
    std::fs::write(bin.join(py_name), "").unwrap();
    let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
    assert!(matches!(
        channel,
        InstallChannel::Pip(python) if python == plain.join(bin_name).join(py_name)
    ));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade_detects_cargo_crates_record() {
    let dir = temp_dir("upgrade-cargo");
    let cargo_home = dir.join(".cargo");
    let bin = cargo_home.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    std::fs::write(bin.join("cairn"), "").unwrap();
    std::fs::write(cargo_home.join(".crates.toml"), "cairn-cli v0.25.0:\n").unwrap();
    let channel = detect_channel_at(&bin.join("cairn"), &cargo_home);
    assert_eq!(channel.name(), "cargo");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn upgrade_unknown_when_no_install_markers() {
    let dir = temp_dir("upgrade-unknown");
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let channel = detect_channel_at(&bin.join("cairn"), Path::new("/nonexistent-cargo-home"));
    assert!(matches!(channel, InstallChannel::Unknown));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unpin_install_manifest_clears_pinned_flag() {
    let dir = temp_dir("unpin-manifest");
    std::fs::create_dir_all(&dir).unwrap();
    let manifest_path = dir.join(INSTALL_MANIFEST);
    std::fs::write(
        &manifest_path,
        r#"{"channel":"install.sh","mode":"release","version":"0.25.8","install_dir":"/opt/cairn/bin","pinned":true}"#,
    )
    .unwrap();
    unpin_install_manifest(&dir).expect("unpin");
    let parsed: Value =
        serde_json::from_str(&std::fs::read_to_string(&manifest_path).unwrap()).unwrap();
    assert_eq!(parsed["pinned"], json!(false));
    assert_eq!(parsed["mode"], json!("release"));
    assert_eq!(parsed["install_dir"], json!("/opt/cairn/bin"));
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn unknown_upgrade_channel_returns_failure() {
    let code = upgrade_for_channel(
        "0.25.0",
        "0.25.8",
        Path::new("/usr/local/bin/cairn"),
        &InstallChannel::Unknown,
    );
    assert_eq!(code, ExitCode::FAILURE);
    let hint = upgrade_manual_hint_lines().join("\n");
    assert!(
        hint.contains("Cannot detect how this cairn was installed"),
        "{hint}"
    );
    assert!(hint.contains("uv tool upgrade"), "{hint}");
    assert!(hint.contains("install.sh"), "{hint}");
    assert!(hint.contains("cargo binstall"), "{hint}");
}

#[test]
fn create_unique_temp_dir_allocates_distinct_exclusive_dirs() {
    let a = create_unique_temp_dir("cairn-test-uniq").expect("first");
    let b = create_unique_temp_dir("cairn-test-uniq").expect("second");
    assert_ne!(a, b);
    assert!(a.is_dir());
    assert!(b.is_dir());
    let _ = std::fs::remove_dir_all(&a);
    let _ = std::fs::remove_dir_all(&b);
}

#[test]
fn daemon_is_live_ignores_dead_pidfile() {
    let env = crate::test_env::EnvScope::new("dead-pidfile");
    let cairn_home = env.dir().join(".cairn");
    std::fs::create_dir_all(&cairn_home).unwrap();
    std::fs::write(cairn_home.join("mcp-daemon.pid"), "99999999\n").unwrap();
    std::fs::write(
        cairn_home.join("mcp-daemon-9877.pid"),
        format!("{}\n", std::process::id()),
    )
    .unwrap();
    assert!(!daemon_is_live());
}

#[test]
fn redact_paths_handles_windows_unc_and_spaced_paths() {
    assert_eq!(
        redact_paths(r"store not found at C:\Users\alice\proj\x.rs"),
        "store not found at [PATH]/x.rs"
    );
    assert_eq!(
        redact_paths("at C:/Users/alice/proj/x.rs end"),
        "at [PATH]/x.rs end"
    );
    assert_eq!(
        redact_paths(r#"{"path":"C:\\Users\\alice\\repo\\main.rs"}"#),
        r#"{"path":"[PATH]/main.rs"}"#
    );
    assert_eq!(
        redact_paths(r#"{\"path\":\"C:\\Users\\alice\\repo\\main.rs\"}"#),
        r#"{\"path\":\"[PATH]/main.rs\"}"#
    );
    assert_eq!(
        redact_paths(r#"{"dir":"C:\\Users\\alice\\repo\\"}"#),
        r#"{"dir":"[PATH]"}"#
    );
    assert_eq!(
        redact_paths(r"at C:\Program Files\My App\bin\cairn.exe --help"),
        "at [PATH]/cairn.exe --help"
    );
    assert_eq!(
        redact_paths("in /Users/alice/My Projects/acme/x.rs and /tmp/b/c.py"),
        "in [PATH]/x.rs and [PATH]/c.py"
    );
    assert_eq!(
        redact_paths(r"see \\server\share\dir\file.txt"),
        "see [PATH]/file.txt"
    );
    assert_eq!(
        redact_paths(r#"{"unc":"\\\\server\\share\\dir\\file.txt"}"#),
        r#"{"unc":"[PATH]/file.txt"}"#
    );
    assert_eq!(
        redact_paths("see /a/b.rs and rel/c.rs"),
        "see [PATH]/b.rs and rel/c.rs"
    );
}

#[test]
fn privacy_strip_redacts_json_quoted_and_basic_auth() {
    let token = "x".repeat(32);
    for key in [
        "api_key",
        "x_api_key",
        "access_token",
        "refresh_token",
        "client_secret",
    ] {
        let payload = format!(r#"{{"{key}":"{token}"}}"#);
        let scrubbed = privacy::strip_private_data(&payload);
        assert!(!scrubbed.contains(&token), "{key}: {scrubbed}");
        assert!(scrubbed.contains("[REDACTED_SECRET]"), "{key}: {scrubbed}");
    }
    let basic = "Authorization: Basic dXNlcjpwYXNz";
    let scrubbed_basic = privacy::strip_private_data(basic);
    assert!(!scrubbed_basic.contains("dXNlcjpwYXNz"), "{scrubbed_basic}");
    let json_basic = r#"{"Authorization": "Basic dXNlcjpwYXNz"}"#;
    let scrubbed_json_basic = privacy::strip_private_data(json_basic);
    assert!(
        !scrubbed_json_basic.contains("dXNlcjpwYXNz"),
        "{scrubbed_json_basic}"
    );
}

#[test]
fn validate_cairn_home_guards_against_foreign_and_unsafe_dirs() {
    let env = crate::test_env::EnvScope::new("validate-home");
    let good = env.dir().join("valid-cairn");
    std::fs::create_dir_all(good.join("0123456789abcdef")).unwrap();
    std::fs::write(good.join("workspaces.json"), "{}\n").unwrap();
    std::fs::write(good.join("config.json"), "{}\n").unwrap();
    std::fs::write(good.join("mcp-daemon-9877.pid"), "99999999\n").unwrap();
    std::fs::write(good.join("mcp-daemon-9877.lock"), "").unwrap();
    std::fs::write(good.join("mcp-connect-9877.lock"), "").unwrap();
    // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
    unsafe { std::env::set_var("CAIRN_HOME", &good) };
    assert!(validate_cairn_home_for_full_removal(&good).is_ok());

    #[cfg(unix)]
    {
        let link = env.dir().join("symlink-cairn");
        std::os::unix::fs::symlink(&good, &link).unwrap();
        unsafe { std::env::set_var("CAIRN_HOME", &link) };
        assert!(
            validate_cairn_home_for_full_removal(&link).is_err(),
            "symlinked CAIRN_HOME must be refused"
        );
        let with_slash = format!("{}/", link.display());
        unsafe { std::env::set_var("CAIRN_HOME", &with_slash) };
        assert!(
            validate_cairn_home_for_full_removal(Path::new(&with_slash)).is_err(),
            "symlinked CAIRN_HOME with trailing slash must be refused"
        );
    }

    let foreign = env.dir().join("foreign-dir");
    std::fs::create_dir_all(&foreign).unwrap();
    std::fs::write(foreign.join("notes.txt"), "keep").unwrap();
    unsafe { std::env::set_var("CAIRN_HOME", &foreign) };
    assert!(validate_cairn_home_for_full_removal(&foreign).is_err());

    unsafe { std::env::set_var("CAIRN_HOME", "relative/path") };
    assert!(validate_cairn_home_for_full_removal(&good).is_err());
}

#[test]
fn remove_daemon_files_deletes_plist_and_log() {
    let dir = temp_dir("daemon-files");
    std::fs::create_dir_all(&dir).unwrap();
    let plist = dir.join("dev.cairn.mcp.plist");
    let log = dir.join("cairn-mcp.log");
    std::fs::write(&plist, "<plist/>").unwrap();
    std::fs::write(&log, "log").unwrap();
    let paths = vec![plist.clone(), log.clone()];
    assert!(remove_daemon_files(&paths, true));
    assert!(plist.exists() && log.exists());
    assert!(remove_daemon_files(&paths, false));
    assert!(!plist.exists() && !log.exists());
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn cairn_home_raw_is_always_absolute() {
    let _env = crate::test_env::EnvScope::new("abs-home");
    // SAFETY: EnvScope holds the env lock and restores CAIRN_HOME on drop.
    unsafe { std::env::set_var("CAIRN_HOME", "rel-cairn-home") };
    let home = cairn_home_raw();
    assert!(home.is_absolute(), "{home:?}");
    assert!(home.ends_with("rel-cairn-home"), "{home:?}");
}
