// F1
//! `install-agents` / `uninstall-agents` / `hooks run` contracts: exit codes,
//! scope-aware target selection, hook side effects, and files on disk.

mod common;

use common::{Fixture, run_cairn};
use std::path::{Path, PathBuf};
#[cfg(any(target_os = "macos", target_os = "linux"))]
use std::process::Child;
use std::process::Command;

const CAIRN_URL: &str = "http://127.0.0.1:9876/mcp";

/// Run the cairn binary with HOME/CAIRN_HOME at `home`, telemetry on, optional `stdin`,
/// and `env` on top; returns `(exit code, stdout + stderr)`.
fn run(
    home: &Path,
    cwd: &Path,
    args: &[&str],
    stdin: Option<&str>,
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    let mut full_env = Vec::with_capacity(env.len() + 1);
    full_env.push(("CAIRN_TELEMETRY", "on"));
    full_env.extend_from_slice(env);
    let out = run_cairn(home, Some(cwd), &full_env, args, stdin);
    (out.code, out.combined())
}

/// An empty directory to use as PATH, so client detection never sees this
/// machine's CLIs.
fn empty_path(home: &Path) -> (PathBuf, String) {
    let dir = home.join("empty-path");
    std::fs::create_dir_all(&dir).expect("empty PATH dir");
    let text = dir.to_string_lossy().into_owned();
    (dir, text)
}

fn read_json_text(text: &str) -> serde_json::Value {
    serde_json::from_str(text.trim()).expect("json output")
}

fn read_json(path: &Path) -> serde_json::Value {
    read_json_text(&std::fs::read_to_string(path).expect("read config"))
}

fn write_json(path: &Path, value: &serde_json::Value) {
    std::fs::create_dir_all(path.parent().expect("parent")).expect("parent");
    std::fs::write(path, serde_json::to_string_pretty(value).expect("json")).expect("write");
}

/// A zcode-shaped cairn MCP registration for `url`.
fn cairn_zcode(url: &str) -> serde_json::Value {
    serde_json::json!({"mcp": {"servers": {"cairn": {"type": "http", "url": url}}}})
}

/// The environment that points the store at the fixture: workspace plus DB.
struct HookEnv {
    ws: String,
}

impl HookEnv {
    fn new(fx: &Fixture) -> Self {
        Self {
            ws: fx.ws.to_string_lossy().into_owned(),
        }
    }

    /// The pinned variables plus `extra`, as command environment entries.
    fn refs<'a>(&'a self, db: &'a str, extra: &[(&'a str, &'a str)]) -> Vec<(&'a str, &'a str)> {
        let mut all = vec![("CAIRN_WORKSPACE", self.ws.as_str()), ("CAIRN_DB", db)];
        all.extend(extra.iter().copied());
        all
    }
}

/// Run `cairn hooks run <entrypoint>` against the fixture store with `payload`
/// on stdin; returns (exit code, output).
fn run_hook(
    fx: &Fixture,
    entrypoint: &str,
    payload: &str,
    env: &[(&str, &str)],
) -> (Option<i32>, String) {
    let pinned = HookEnv::new(fx);
    run(
        &fx.home,
        &fx.repo,
        &["hooks", "run", entrypoint],
        Some(payload),
        &pinned.refs(&fx.db, env),
    )
}

fn edit_source(fx: &Fixture) {
    std::fs::write(
        fx.repo.join("mod.py"),
        "def one():\n    return 1\n\n\ndef two():\n    return 2\n",
    )
    .expect("edit source");
}

/// The markdown file under `root` whose text contains `needle`.
fn find_markdown(root: &Path, needle: &str) -> Option<PathBuf> {
    for entry in std::fs::read_dir(root).ok()?.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if let Some(found) = find_markdown(&path, needle) {
                return Some(found);
            }
        } else if path.extension().is_some_and(|ext| ext == "md")
            && std::fs::read_to_string(&path).is_ok_and(|text| text.contains(needle))
        {
            return Some(path);
        }
    }
    None
}

#[test]
fn post_edit_hook_reindexes_the_named_file_and_skips_pathless_payloads() {
    let fx = Fixture::new("hook-post-edit");
    fx.build();
    edit_source(&fx);
    let baseline = fx.build_runs();

    let (code, out) = run_hook(&fx, "post_edit", "{}", &[]);
    assert_eq!(code, Some(0), "{out}");
    assert_eq!(
        fx.build_runs(),
        baseline,
        "a pathless payload must not run a workspace-wide update"
    );

    let payload = serde_json::json!({
        "tool_name": "Edit",
        "tool_input": {"file_path": fx.repo.join("mod.py")},
    })
    .to_string();
    let (code, out) = run_hook(&fx, "post_edit", &payload, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.is_empty(),
        "post_edit prints nothing when update exits 0: {out}"
    );
    assert_eq!(
        fx.build_runs()[0],
        ("incremental".to_string(), Some(1)),
        "{out}"
    );
}

#[test]
fn pre_search_hook_hints_indexed_symbols_and_phrases_without_blocking() {
    let fx = Fixture::new("hook-pre-search");
    std::fs::write(
        fx.repo.join("orders.py"),
        "def load_order_totals():\n    return 1\n",
    )
    .expect("source");
    fx.build();
    let payload = |tool: &str, pattern: &str| {
        serde_json::json!({"tool_name": tool, "tool_input": {"pattern": pattern}}).to_string()
    };
    let context = |out: &str| -> String {
        let value = read_json_text(out);
        assert_eq!(value["hookSpecificOutput"]["hookEventName"], "PreToolUse");
        assert!(value.get("decision").is_none(), "{out}");
        value["hookSpecificOutput"]["additionalContext"]
            .as_str()
            .expect("context")
            .to_string()
    };

    let (code, out) = run_hook(
        &fx,
        "pre_search",
        &payload("Grep", "load_order_totals"),
        &[],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        context(&out).contains("cairn def load_order_totals"),
        "{out}"
    );

    let (_, out) = run_hook(
        &fx,
        "pre_search",
        &payload("Glob", "**/load_order_totals.py"),
        &[],
    );
    assert!(
        context(&out).contains("cairn callers load_order_totals"),
        "{out}"
    );

    let (_, out) = run_hook(
        &fx,
        "pre_search",
        &payload("Grep", "refund policy for late orders"),
        &[],
    );
    assert!(context(&out).contains("cairn story"), "{out}");

    let grep = payload("Grep", "purchases");
    let (_, out) = run_hook(&fx, "pre_search", &grep, &[]);
    assert!(out.is_empty(), "an unknown word must stay silent: {out}");
    let (code, out) = run(
        &fx.home,
        &fx.repo,
        &["term", "add", "Purchase", "--code", "order"],
        None,
        &HookEnv::new(&fx).refs(&fx.db, &[]),
    );
    assert_eq!(code, Some(0), "{out}");
    let (_, out) = run_hook(&fx, "pre_search", &grep, &[]);
    assert!(context(&out).contains("purchases = order"), "{out}");

    for (tool, pattern) in [
        ("Grep", "unknown_symbol_name"),
        ("Grep", "TODO"),
        ("Glob", "**/*.py"),
    ] {
        let (code, out) = run_hook(&fx, "pre_search", &payload(tool, pattern), &[]);
        assert_eq!(code, Some(0), "{out}");
        assert!(out.is_empty(), "{tool} {pattern} must stay silent: {out}");
    }
    let (code, out) = run_hook(&fx, "pre_search", "{}", &[]);
    assert_eq!((code, out.as_str()), (Some(0), ""));

    let (code, out) = run_hook(
        &fx,
        "pre_search",
        &payload("Grep", "load_order_totals"),
        &[("CAIRN_HOOK_CHILD", "1")],
    );
    assert_eq!(
        (code, out.as_str()),
        (Some(0), ""),
        "hook children stay silent"
    );
}

#[test]
fn hooks_run_is_a_no_op_inside_a_hook_spawned_process_tree() {
    let fx = Fixture::new("hook-child");
    fx.build();
    edit_source(&fx);
    let baseline = fx.build_runs();

    let payload = serde_json::json!({
        "tool_input": {"file_path": fx.repo.join("mod.py")},
    })
    .to_string();
    let (code, out) = run_hook(&fx, "post_edit", &payload, &[("CAIRN_HOOK_CHILD", "1")]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        fx.build_runs() == baseline,
        "a nested agent's hooks must not re-enter: {out}"
    );

    // The guard never hides a misconfigured entrypoint.
    let (code, out) = run_hook(&fx, "no_such_hook", "{}", &[("CAIRN_HOOK_CHILD", "1")]);
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains("unknown hook"), "{out}");
}

#[test]
fn post_edit_hook_never_runs_the_stale_marking_pass() {
    let fx = Fixture::new("hook-no-validate");
    fx.build();
    // The bundle the hook's children resolve from the environment.
    let pinned = HookEnv::new(&fx);
    let (_, out) = run(
        &fx.home,
        &fx.repo,
        &["config", "--json"],
        None,
        &pinned.refs(&fx.db, &[]),
    );
    let knowledge = read_json_text(&out)["knowledge"]
        .as_str()
        .expect("knowledge path in config output")
        .to_string();
    // A memory citing a file that is not in the graph is what `validate-paths
    // --mark` would expire.
    let (ok, out) = common::cairn(
        &fx.home,
        Some(&fx.ws),
        None,
        &[
            "memory",
            "record",
            "decision",
            "Dead reference",
            "--body",
            "See `missing/ghost_file.py` for the details.",
            "--db",
            &fx.db,
            "--knowledge",
            &knowledge,
        ],
    );
    assert!(ok, "{out}");
    let memory = find_markdown(Path::new(&knowledge), "Dead reference").expect("memory file");

    edit_source(&fx);
    let payload =
        serde_json::json!({"tool_input": {"file_path": fx.repo.join("mod.py")}}).to_string();
    let (code, out) = run_hook(&fx, "post_edit", &payload, &[]);
    assert_eq!(code, Some(0), "{out}");
    let text = std::fs::read_to_string(&memory).expect("memory file");
    assert!(
        !text.contains("stale: true") && !text.contains("valid_until"),
        "the hook must not mark or expire memories: {text}"
    );
}

#[test]
fn install_agents_yes_judges_installed_for_the_requested_scope() {
    let fx = Fixture::new("agents-scope");
    std::fs::create_dir_all(fx.home.join(".zcode")).expect("zcode detected");
    let (_dir, path) = empty_path(&fx.home);

    // A workspace install is not a global one: `--scope global` has work to do.
    write_json(
        &fx.ws.join(".zcode").join("config.json"),
        &cairn_zcode(CAIRN_URL),
    );
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "-y", "--scope", "global"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let global = read_json(&fx.home.join(".zcode").join("cli").join("config.json"));
    assert!(
        global["mcp"]["servers"]["cairn"]["url"].is_string(),
        "the global install must run: {out}"
    );

    // A global install is not a workspace one: a fresh workspace still gets its files.
    let fresh = fx.home.join("fresh-ws");
    std::fs::create_dir_all(&fresh).expect("ws");
    let (code, out) = run(
        &fx.home,
        &fresh,
        &["install-agents", "-y"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let workspace = read_json(&fresh.join(".zcode").join("config.json"));
    assert!(
        workspace["mcp"]["servers"]["cairn"]["url"].is_string(),
        "a global registration must not read as a workspace install: {out}"
    );
}

#[test]
fn install_agents_yes_force_overwrites_instead_of_returning_early() {
    let fx = Fixture::new("agents-force");
    std::fs::create_dir_all(fx.home.join(".zcode")).expect("zcode detected");
    let (_dir, path) = empty_path(&fx.home);
    write_json(
        &fx.ws.join(".zcode").join("config.json"),
        &cairn_zcode(CAIRN_URL),
    );

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "-y", "--force"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        fx.ws.join("AGENTS.md").exists(),
        "--force must run the installers over an installed client: {out}"
    );
}

#[test]
fn install_agents_exits_non_zero_when_a_requested_write_fails() {
    let fx = Fixture::new("agents-write-fails");
    let (_dir, path) = empty_path(&fx.home);
    std::fs::create_dir_all(fx.ws.join(".cursor").join("rules").join("cairn.mdc"))
        .expect("a directory where the rule file belongs");

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "cursor", "-y", "--force"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(1), "a failed write must fail the command: {out}");
    assert!(out.contains("FAILED: could not write"), "{out}");
}

#[test]
fn uninstall_agents_exits_non_zero_when_a_removal_fails() {
    let fx = Fixture::new("agents-remove-fails");
    let (_dir, path) = empty_path(&fx.home);
    // A directory where a generated agent file belongs: remove_file fails for
    // every user, root included.
    let blocked = fx.ws.join(".claude").join("agents").join("cairn-agent.md");
    std::fs::create_dir_all(&blocked).expect("blocked slot");
    let (code, out) = run(
        &fx.home,
        &fx.home,
        &[
            "uninstall-agents",
            "--client",
            "claude",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
        ],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(
        code,
        Some(1),
        "a failed removal must fail the command: {out}"
    );
    assert!(out.contains("FAILED: could not remove"), "{out}");
    assert!(blocked.is_dir());
}

#[test]
fn uninstall_agents_without_a_tty_covers_installed_but_undetected_clients() {
    let fx = Fixture::new("agents-uninstall-undetected");
    let (_dir, path) = empty_path(&fx.home);
    let config = fx.ws.join("opencode.json");
    write_json(
        &config,
        &serde_json::json!({"mcp": {
            "user": {"type": "remote", "url": "http://user/mcp"},
            "cairn": {"type": "remote", "url": CAIRN_URL},
        }}),
    );

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["uninstall-agents"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let after = read_json(&config);
    assert!(
        after["mcp"].get("cairn").is_none(),
        "an installed client must be uninstalled even when undetected: {out}"
    );
    assert_eq!(after["mcp"]["user"]["url"], "http://user/mcp");
}

#[test]
fn usage_errors_exit_two() {
    let fx = Fixture::new("agents-usage");
    let (_dir, path) = empty_path(&fx.home);
    for args in [
        ["install-agents", "--client", "bogus"],
        ["install-agents", "--scope", "workspce"],
        ["install-agents", "--scope", "all"],
        ["uninstall-agents", "--client", "bogus"],
        ["uninstall-agents", "--scope", "bogus"],
    ] {
        let (code, out) = run(&fx.home, &fx.ws, &args, None, &[("PATH", &path)]);
        assert_eq!(code, Some(2), "{args:?} is a usage error: {out}");
    }
}

#[test]
fn global_install_without_the_client_cli_exits_non_zero() {
    let fx = Fixture::new("agents-global-no-cli");
    let (_dir, path) = empty_path(&fx.home);

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &[
            "install-agents",
            "--client",
            "claude",
            "-y",
            "--scope",
            "global",
        ],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(
        code,
        Some(1),
        "an unregistered global MCP server is a failure: {out}"
    );
    assert!(out.contains("`claude` CLI was not found"), "{out}");
}

#[test]
fn dry_run_lists_hook_repos_and_the_embedded_key_note() {
    let fx = Fixture::new("agents-dry-run");
    let (_dir, path) = empty_path(&fx.home);
    // CAIRN_HOME is the fixture home, so the persisted key lives at its root.
    std::fs::write(fx.home.join("mcp-api-key"), "test-key").expect("key");

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &[
            "install-agents",
            "--client",
            "opencode",
            "-y",
            "--dry-run",
            "--git-hooks",
        ],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("Would install git hooks in: repo"), "{out}");
    assert!(
        out.contains("would embed the daemon API key"),
        "the key note belongs in the dry-run output too: {out}"
    );
    assert!(
        !fx.repo
            .join(".git")
            .join("hooks")
            .join("post-commit")
            .exists(),
        "a dry run writes nothing"
    );
}

#[test]
fn git_hook_reporting_names_the_hook_left_in_place_and_the_missing_repos() {
    let fx = Fixture::new("agents-git-hooks");
    let (_dir, path) = empty_path(&fx.home);
    let hooks = fx.repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks).expect("hooks dir");
    std::fs::write(hooks.join("post-commit"), "#!/bin/sh\necho user\n").expect("user hook");

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &[
            "hooks",
            "install",
            "--workspace",
            fx.ws.to_str().expect("utf8"),
        ],
        None,
        &[],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("repo: left post-commit untouched (existing non-cairn hook)"),
        "{out}"
    );
    assert_eq!(
        std::fs::read(hooks.join("post-commit")).expect("bytes"),
        b"#!/bin/sh\necho user\n"
    );

    // install-agents --git-hooks gives the same guidance as `hooks install`.
    let bare = fx.home.join("bare-ws");
    std::fs::create_dir_all(&bare).expect("ws");
    let (code, out) = run(
        &fx.home,
        &bare,
        &[
            "install-agents",
            "--client",
            "zcode",
            "-y",
            "--git-hooks",
            "--workspace",
            bare.to_str().expect("utf8"),
        ],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("No git repositories found in this workspace"),
        "{out}"
    );
}

#[test]
fn installed_claude_hooks_bind_the_session_and_failure_events() {
    let fx = Fixture::new("agents-claude-events");
    let (_dir, path) = empty_path(&fx.home);

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "claude", "-y"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let hooks = read_json(&fx.ws.join(".claude").join("settings.json"))["hooks"].clone();
    assert!(
        hooks.get("Stop").is_none(),
        "Stop fires after every response: {hooks}"
    );
    assert!(
        hooks["SessionEnd"][0]["hooks"][0]["command"]
            .as_str()
            .is_some_and(|c| c.ends_with("hooks run session_end"))
    );
    assert!(
        hooks["PostToolUseFailure"][0]["hooks"][0]["command"]
            .as_str()
            .is_some_and(|c| c.ends_with("hooks run post_tool_failure"))
    );
    assert_eq!(hooks["PostToolUse"].as_array().expect("entries").len(), 1);

    let cursor_hooks = fx.ws.join(".cursor").join("hooks.json");
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "cursor", "-y"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let cursor = read_json(&cursor_hooks);
    assert_eq!(cursor["version"], 1);
    assert_eq!(cursor["hooks"]["sessionEnd"][0]["timeout"], 60);
    assert_eq!(cursor["hooks"]["afterFileEdit"][0]["timeout"], 10);
}

#[test]
fn post_edit_hook_is_quiet_for_a_path_outside_the_workspace() {
    let fx = Fixture::new("hook-outside");
    fx.build();
    let baseline = fx.build_runs();
    let outside = fx.home.join("elsewhere").join("mod.py");
    std::fs::create_dir_all(outside.parent().expect("parent")).expect("dir");
    std::fs::write(&outside, "def outside():\n    return 0\n").expect("file");

    let payload = serde_json::json!({"tool_input": {"file_path": outside}}).to_string();
    let (code, out) = run_hook(&fx, "post_edit", &payload, &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.trim().is_empty(),
        "an edit outside the workspace prints nothing: {out}"
    );
    assert!(fx.build_runs() == baseline, "{out}");
}

/// `git` in `dir` with only `global_config` as the user's config.
fn git_with_config(dir: &Path, args: &[&str], global_config: &Path) -> std::process::Output {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", global_config)
        .output()
        .expect("git")
}

#[test]
fn git_hooks_refuse_a_hooks_path_shared_through_the_global_config() {
    let fx = Fixture::new("hooks-shared");
    let gitconfig = fx.home.join("gitconfig");
    let shared = fx.home.join("shared-hooks");
    std::fs::create_dir_all(&shared).expect("shared dir");
    // The user's global config points every repository at one shared directory.
    // A quoted forward-slash path is a valid config value on every platform.
    let shared_config = shared.display().to_string().replace('\\', "/");
    std::fs::write(
        &gitconfig,
        format!("[core]\n\thooksPath = \"{shared_config}\"\n"),
    )
    .expect("global config");
    let gitconfig_text = gitconfig.to_string_lossy().into_owned();
    let env = [
        ("GIT_CONFIG_NOSYSTEM", "1"),
        ("GIT_CONFIG_GLOBAL", gitconfig_text.as_str()),
    ];
    assert!(
        git_with_config(&fx.repo, &["init", "-q"], &gitconfig)
            .status
            .success()
    );
    let ws = fx.ws.to_str().expect("utf8 ws");
    let note = "core.hooksPath is set outside the repository; cairn does not install into a shared hooks directory";

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["hooks", "install", "--workspace", ws],
        None,
        &env,
    );
    assert_eq!(code, Some(1), "a shared hooks directory is refused: {out}");
    assert!(out.contains(note), "{out}");
    assert_eq!(std::fs::read_dir(&shared).expect("shared dir").count(), 0);
    assert!(
        !fx.repo
            .join(".git")
            .join("hooks")
            .join("post-commit")
            .exists()
    );

    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "zcode", "-y", "--git-hooks"],
        None,
        &env,
    );
    assert_eq!(code, Some(1), "{out}");
    assert!(out.contains(&format!("note: repo: {note}")), "{out}");

    // Without the shared hooksPath the same repository receives its hooks.
    std::fs::write(&gitconfig, "").expect("empty global config");
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["hooks", "install", "--workspace", ws],
        None,
        &env,
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        fx.repo
            .join(".git")
            .join("hooks")
            .join("post-commit")
            .is_file(),
        "{out}"
    );
}

/// Point the daemon bind discovery of the fixture home at a closed port: a
/// launchd plist on macOS, a pidfile naming a process whose command line
/// carries the port on Linux; the holder process is returned for cleanup.
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn pin_closed_daemon_port(fx: &Fixture) -> Option<Child> {
    #[cfg(target_os = "macos")]
    {
        let plist = fx
            .home
            .join("Library")
            .join("LaunchAgents")
            .join("dev.cairn.mcp.plist");
        std::fs::create_dir_all(plist.parent().expect("parent")).expect("dir");
        std::fs::write(
            &plist,
            "<plist><dict><key>ProgramArguments</key><array><string>cairn</string>\
             <string>serve</string><string>run</string><string>--port</string><string>1</string>\
             </array></dict></plist>",
        )
        .expect("plist");
        None
    }
    #[cfg(target_os = "linux")]
    {
        use std::os::unix::process::CommandExt as _;
        use std::process::Stdio;

        // Spawn `/bin/sh` directly with a cairn argv[0] and script operand `serve`
        // so POSIX sh never parses `--port` and `/proc/<pid>/cmdline` stays exact.
        let holder_dir = fx.home.join("fake-bin");
        std::fs::create_dir_all(&holder_dir).expect("holder dir");
        std::fs::write(holder_dir.join("serve"), "read _\n").expect("serve script");
        let mut holder = Command::new("/bin/sh")
            .arg0(holder_dir.join("cairn"))
            .args(["serve", "run", "--port", "1"])
            .current_dir(&holder_dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .expect("port holder");
        let pidfile = fx.home.join("mcp-daemon.pid");
        std::fs::write(&pidfile, format!("{}\n", holder.id())).expect("pidfile");
        std::thread::sleep(std::time::Duration::from_millis(150));
        assert!(
            holder.try_wait().expect("holder status").is_none(),
            "port holder exited early: {:?}",
            holder.try_wait().expect("holder status")
        );
        assert_eq!(
            cairn_daemon::lifecycle::live_pidfile_pid_at(&pidfile),
            Some(holder.id()),
            "pidfile holder must pass liveness and cmdline checks (cmdline={:?})",
            cairn_daemon::lifecycle::pid_cmdline(holder.id()),
        );
        let cmdline = cairn_daemon::lifecycle::pid_cmdline(holder.id()).expect("cmdline");
        let parts: Vec<&str> = cmdline.split_whitespace().collect();
        assert_eq!(
            cairn_daemon::lifecycle::args_bind(&parts),
            (Some(1), None),
            "holder cmdline must bind port 1: {cmdline:?}"
        );
        Some(holder)
    }
}

#[test]
#[cfg(any(target_os = "macos", target_os = "linux"))]
fn dry_run_does_not_probe_the_daemon() {
    let fx = Fixture::new("agents-dry-run-probe");
    let (_dir, path) = empty_path(&fx.home);
    let mut holder = pin_closed_daemon_port(&fx);
    let env = [("PATH", path.as_str())];

    // A real run traces its registrations to a live daemon.
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "zcode", "-y"],
        None,
        &env,
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("note: daemon at http://127.0.0.1:1/mcp unreachable"),
        "the real run probes the daemon: {out}"
    );

    // A dry run registers nothing and probes nothing.
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "zcode", "-y", "--dry-run"],
        None,
        &env,
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        !out.contains("unreachable") && !out.contains("`cairn connect` to start it"),
        "a dry run must not probe the daemon: {out}"
    );
    if let Some(holder) = holder.as_mut() {
        let _ = holder.kill();
        let _ = holder.wait();
    }
}

/// The install manifest at `base`.
fn manifest(base: &Path) -> serde_json::Value {
    read_json(&base.join(".agents").join(".cairn-manifest.json"))
}

/// Rewrite `rel` under `base` and record its new hash, as an older cairn would have written it.
fn record_as_written(base: &Path, rel: &str, content: &str, client: &str, kind: &str) {
    use sha2::Digest as _;
    let path = base.join(rel);
    std::fs::create_dir_all(path.parent().expect("parent")).expect("dir");
    std::fs::write(&path, content).expect("write");
    let sha: String = sha2::Sha256::digest(content.as_bytes())
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    let mut value = manifest(base);
    value["files"][rel] = serde_json::json!({
        "client": client, "kind": kind, "version": "0.0.1", "sha256": sha,
    });
    write_json(&base.join(".agents").join(".cairn-manifest.json"), &value);
}

fn set_manifest_version(base: &Path, version: &str) {
    let mut value = manifest(base);
    value["cairn_version"] = serde_json::json!(version);
    write_json(&base.join(".agents").join(".cairn-manifest.json"), &value);
}

#[test]
fn install_agents_refresh_updates_cairn_files_keeps_hand_edits_and_removes_stale_ones() {
    let fx = Fixture::new("agents-refresh");
    let (_dir, path) = empty_path(&fx.home);
    let version = env!("CARGO_PKG_VERSION");
    let install = |args: &[&str]| run(&fx.home, &fx.ws, args, None, &[("PATH", &path)]);

    let (code, out) = install(&["install-agents", "--client", "claude", "-y"]);
    assert_eq!(code, Some(0), "{out}");
    let skill = fx.ws.join(".agents/skills/cairn/SKILL.md");
    let read = |p: &Path| std::fs::read_to_string(p).expect("read");
    assert!(
        read(&skill).contains(&format!("\ncairn-version: {version}\n---\n")),
        "frontmatter carries the version"
    );
    assert!(
        read(&fx.ws.join("CLAUDE.md"))
            .starts_with(&format!("<!-- cairn:generated cairn-version={version} -->")),
        "a file without frontmatter carries it in the marker"
    );
    let recorded = manifest(&fx.ws);
    assert_eq!(recorded["cairn_version"], version);
    assert_eq!(recorded["clients"], serde_json::json!(["claude"]));
    assert_eq!(
        recorded["files"][".agents/skills/cairn/SKILL.md"]["version"],
        version
    );
    #[cfg(unix)]
    assert_eq!(
        recorded["files"][".claude/commands/cairn.md"]["kind"],
        "link"
    );

    set_manifest_version(&fx.ws, "0.0.1");
    record_as_written(
        &fx.ws,
        ".agents/skills/cairn/SKILL.md",
        "older skill\n",
        "shared",
        "file",
    );
    record_as_written(
        &fx.ws,
        ".agents/skills/cairn/references/retired.md",
        "no longer shipped\n",
        "shared",
        "file",
    );
    let retired_script = fx.ws.join(".agents/skills/cairn/scripts/impact_guard.py");
    std::fs::create_dir_all(retired_script.parent().expect("parent")).expect("dir");
    std::fs::write(&retired_script, "<!-- cairn:generated -->\nprint(1)\n").expect("script");
    let edited = fx.ws.join(".agents/commands/cairn-ship.md");
    let mine = format!("{}\nmy team's extra step\n", read(&edited));
    std::fs::write(&edited, &mine).expect("hand edit");
    let retired_agent = fx.ws.join(".agents/agents/cairn-explorer.md");
    std::fs::write(
        &retired_agent,
        "---\nname: cairn-explorer\n---\n\n<!-- cairn:generated -->\n",
    )
    .expect("retired agent");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        "../../.agents/agents/cairn-explorer.md",
        fx.ws.join(".claude/agents/cairn-explorer.md"),
    )
    .expect("retired link");
    let old_instructions = "<!-- cairn:generated -->\n\nolder instructions\n";
    std::fs::write(fx.ws.join("CLAUDE.md"), old_instructions).expect("old CLAUDE.md");
    let mut unrecorded = manifest(&fx.ws);
    unrecorded["files"]
        .as_object_mut()
        .expect("files")
        .remove("CLAUDE.md");
    write_json(
        &fx.ws.join(".agents").join(".cairn-manifest.json"),
        &unrecorded,
    );

    let (code, out) = install(&["install-agents", "--refresh"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(
        read(&skill).contains(&format!("cairn-version: {version}")),
        "an unchanged older file is updated: {out}"
    );
    assert_eq!(read(&edited), mine, "a hand edit is never overwritten");
    assert!(
        out.contains("kept:    1 hand-edited") && out.contains("cairn-ship.md"),
        "{out}"
    );
    assert!(
        !fx.ws
            .join(".agents/skills/cairn/references/retired.md")
            .exists()
    );
    assert!(
        !retired_script.parent().expect("scripts").exists(),
        "a file only an older release shipped is removed with its directory: {out}"
    );
    assert!(!retired_agent.exists(), "a retired agent is removed: {out}");
    assert!(
        fx.ws
            .join(".claude/agents/cairn-explorer.md")
            .symlink_metadata()
            .is_err(),
        "a link to a retired agent is removed: {out}"
    );
    assert_eq!(read(&fx.ws.join("CLAUDE.md")), old_instructions);
    assert_eq!(manifest(&fx.ws)["cairn_version"], version);

    let (code, out) = install(&["install-agents", "--refresh", "--force"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(!read(&edited).contains("my team's extra step"), "{out}");
    assert!(
        read(&fx.ws.join("CLAUDE.md")).contains("cairn-version="),
        "--force replaces instructions an unrecorded release stamped: {out}"
    );
}

#[test]
fn install_agents_copy_records_copies_that_refresh_keeps_as_copies() {
    let fx = Fixture::new("agents-copy");
    let (_dir, path) = empty_path(&fx.home);
    let install = |args: &[&str]| run(&fx.home, &fx.ws, args, None, &[("PATH", &path)]);

    let (code, out) = install(&["install-agents", "--client", "claude", "-y", "--copy"]);
    assert_eq!(code, Some(0), "{out}");
    let command = fx.ws.join(".claude/commands/cairn.md");
    let is_copy = |p: &Path| p.symlink_metadata().expect("meta").file_type().is_file();
    assert!(is_copy(&command));
    assert!(is_copy(&fx.ws.join(".claude/skills/cairn/SKILL.md")));
    assert!(
        !fx.ws
            .join(".claude/skills/cairn")
            .symlink_metadata()
            .expect("meta")
            .file_type()
            .is_symlink()
    );
    assert_eq!(
        manifest(&fx.ws)["files"][".claude/commands/cairn.md"]["kind"],
        "copy"
    );

    record_as_written(
        &fx.ws,
        ".claude/commands/cairn.md",
        "older command\n",
        "claude",
        "copy",
    );

    let (code, out) = install(&["install-agents", "--refresh"]);
    assert_eq!(code, Some(0), "{out}");
    assert!(is_copy(&command), "a copied install stays copied: {out}");
    assert_eq!(
        std::fs::read_to_string(&command).expect("command"),
        std::fs::read_to_string(fx.ws.join(".agents/commands/cairn.md")).expect("hub"),
        "the copy is refreshed from the hub rendering"
    );
}

#[test]
fn session_start_and_doctor_report_agent_files_older_than_the_binary() {
    let fx = Fixture::new("agents-drift");
    fx.build();
    let (_dir, path) = empty_path(&fx.home);
    let ws = fx.ws.to_string_lossy().into_owned();
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "claude", "-y"],
        None,
        &[("PATH", &path)],
    );
    assert_eq!(code, Some(0), "{out}");
    let doctor = || {
        let (_, out) = run(
            &fx.home,
            &fx.repo,
            &["doctor", "--json", "--db", &fx.db],
            None,
            &[("CAIRN_WORKSPACE", &ws)],
        );
        read_json_text(&out)["checks"]
            .as_array()
            .expect("checks")
            .iter()
            .find(|c| c["name"] == "agent_files")
            .cloned()
            .expect("agent_files check")
    };

    let (_, out) = run_hook(&fx, "session_start", "{}", &[]);
    assert!(!out.contains("install-agents --refresh"), "{out}");
    assert_eq!(doctor()["status"], "PASS");

    set_manifest_version(&fx.ws, "0.0.1");
    let (code, out) = run_hook(&fx, "session_start", "{}", &[]);
    assert_eq!(code, Some(0), "{out}");
    assert!(out.contains("workspace 0.0.1"), "{out}");
    assert!(out.contains("Ask the user"), "{out}");
    assert!(out.contains("`cairn install-agents --refresh`"), "{out}");
    assert!(
        out.contains("`cairn install-agents --refresh --all-workspaces`"),
        "{out}"
    );
    let check = doctor();
    assert_eq!(check["status"], "WARN", "{check}");
    assert!(
        check["hint"]
            .as_str()
            .is_some_and(|h| h.contains("cairn install-agents --refresh")),
        "{check}"
    );
}

const FLOW_SOURCE: &str = "class Forbidden(Exception):\n    pass\n\n\n\
def delete_item(item_id, user):\n    item = find_item(item_id)\n    if item.owner != user:\n        \
raise Forbidden(\"only the owner may delete an item\")\n    remove_item(item)\n\n\n\
def find_item(item_id):\n    return None\n\n\n\
def remove_item(item):\n    return item\n";

#[test]
fn a_confirmed_flow_renders_a_linked_skill_that_follows_its_code() {
    let fx = Fixture::new("flow-skill");
    std::fs::write(fx.repo.join("mod.py"), FLOW_SOURCE).expect("source");
    fx.build();
    let (_dir, path) = empty_path(&fx.home);
    let ws = fx.ws.to_string_lossy().into_owned();
    let env = [("CAIRN_WORKSPACE", ws.as_str()), ("PATH", path.as_str())];
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &["install-agents", "--client", "claude", "-y"],
        None,
        &env,
    );
    assert_eq!(code, Some(0), "{out}");
    let story = "# Delete an item\n\nAC1: Only the owner may delete an item.\n";
    let (code, out) = run(
        &fx.home,
        &fx.ws,
        &[
            "story",
            story,
            "--entry",
            "delete_item",
            "--confirm",
            "--db",
            &fx.db,
        ],
        None,
        &env,
    );
    assert_eq!(code, Some(0), "{out}");
    assert!(
        out.contains("Flow skill cairn-flow-delete-an-item: rendered"),
        "{out}"
    );

    let hub = fx
        .ws
        .join(".agents/skills/cairn-flow-delete-an-item/SKILL.md");
    let skill = std::fs::read_to_string(&hub).expect("flow skill");
    for part in [
        "name: cairn-flow-delete-an-item",
        "cairn-version: ",
        "```mermaid",
        "`delete_item`",
        "`remove_item`",
        "AC1 (enforced): Only the owner may delete an item.",
        story.trim(),
    ] {
        assert!(skill.contains(part), "{part:?} missing from:\n{skill}");
    }
    let link = fx
        .ws
        .join(".claude/skills/cairn-flow-delete-an-item/SKILL.md");
    assert!(
        std::fs::symlink_metadata(&link)
            .expect("link")
            .file_type()
            .is_symlink()
    );
    assert_eq!(std::fs::read_to_string(&link).expect("linked skill"), skill);
    assert_eq!(
        manifest(&fx.ws)["files"][".agents/skills/cairn-flow-delete-an-item/SKILL.md"]["client"],
        "flows"
    );

    let source = fx.repo.join("mod.py");
    std::fs::write(
        &source,
        FLOW_SOURCE.replace("    return item\n", "    return [item]\n"),
    )
    .expect("edit");
    let (ok, out) = fx.update_file(&source);
    assert!(ok, "{out}");
    let refreshed = std::fs::read_to_string(&hub).expect("refreshed skill");
    assert_ne!(
        refreshed, skill,
        "an edit inside the flow re-renders its skill"
    );
    assert!(!refreshed.contains("STALE"), "{refreshed}");

    std::fs::write(&source, FLOW_SOURCE.replace("find_item", "fetch_item")).expect("rename");
    let (ok, out) = fx.update_file(&source);
    assert!(ok, "{out}");
    let stale = std::fs::read_to_string(&hub).expect("stale skill");
    assert!(stale.contains("cairn-flow-stale: true"), "{stale}");
    assert!(
        stale.contains("No longer in the code: find_item (mod.py)"),
        "{stale}"
    );
    let (_, out) = run(
        &fx.home,
        &fx.repo,
        &["doctor", "--json", "--db", &fx.db],
        None,
        &env,
    );
    let check = read_json_text(&out)["checks"]
        .as_array()
        .expect("checks")
        .iter()
        .find(|c| c["name"] == "flow_skills")
        .cloned()
        .expect("flow_skills check");
    assert_eq!(check["status"], "WARN", "{check}");
    assert!(
        check["hint"]
            .as_str()
            .is_some_and(|h| h.contains("cairn story --recheck delete-an-item")),
        "{check}"
    );
}
