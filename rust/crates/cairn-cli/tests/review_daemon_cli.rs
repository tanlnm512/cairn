// F8
//! CLI-boundary daemon, connect, dashboard, and git-hooks contracts.

mod common;

use std::io::{BufRead, BufReader};
use std::net::TcpListener;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use common::*;

/// Free ephemeral port on 127.0.0.1 for isolated daemon/dashboard tests.
fn free_port() -> u16 {
    TcpListener::bind("127.0.0.1:0")
        .expect("bind ephemeral port")
        .local_addr()
        .expect("local addr")
        .port()
}

/// Ensures a spawned child process is killed and reaped on drop.
struct ChildGuard(Option<Child>);

impl ChildGuard {
    fn new(child: Child) -> Self {
        Self(Some(child))
    }

    /// The child's process id, for a signal sent from the Unix SIGTERM test.
    #[cfg(unix)]
    fn id(&self) -> u32 {
        self.0.as_ref().expect("live child").id()
    }

    fn take_stdout(&mut self) -> std::process::ChildStdout {
        self.0
            .as_mut()
            .expect("live child")
            .stdout
            .take()
            .expect("piped stdout")
    }

    fn take_stderr(&mut self) -> std::process::ChildStderr {
        self.0
            .as_mut()
            .expect("live child")
            .stderr
            .take()
            .expect("piped stderr")
    }

    fn exit_status(&mut self) -> Option<std::process::ExitStatus> {
        self.0.as_mut()?.try_wait().expect("child status")
    }

    /// Wait for the child to exit within `timeout`, `None` while it is still running.
    #[cfg(unix)]
    fn wait_exit(&mut self, timeout: Duration) -> Option<std::process::ExitStatus> {
        let child = self.0.as_mut()?;
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if let Ok(Some(status)) = child.try_wait() {
                self.0 = None;
                return Some(status);
            }
            std::thread::sleep(Duration::from_millis(25));
        }
        None
    }
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.0.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Start `serve run` and wait for its /healthz. Under load the port from `free_port` can still be
/// held for a moment when the daemon binds it, so only that exit starts the daemon again.
fn start_daemon(fx: &Fixture, mut cmd: Command, port: u16) -> (ChildGuard, serde_json::Value) {
    let timeout = Duration::from_secs(30);
    let deadline = Instant::now() + timeout;
    let log = fx.home.join("serve-run.log");
    let mut spawn = || {
        cmd.stdout(Stdio::null())
            .stderr(std::fs::File::create(&log).expect("daemon log"));
        ChildGuard::new(cmd.spawn().expect("spawn serve run"))
    };
    let mut daemon = spawn();
    while Instant::now() < deadline {
        if let Some(payload) = cairn_daemon::lifecycle::healthz_json(port, "127.0.0.1") {
            return (daemon, payload);
        }
        if let Some(status) = daemon.exit_status() {
            let stderr = std::fs::read_to_string(&log).expect("daemon log");
            let port_in_use = ["(os error 48)", "(os error 98)", "(os error 10048)"]
                .iter()
                .any(|code| stderr.contains(code));
            assert!(port_in_use, "serve run exited with {status}: {stderr}");
            daemon = spawn();
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    panic!("daemon on 127.0.0.1:{port} did not answer /healthz within {timeout:?}");
}

#[test]
fn serve_outer_flags_forward_or_reject_at_cli_boundary() {
    let fx = Fixture::new("serve-outer-flags");
    let port = free_port();
    let port_str = port.to_string();

    // Outer --port forwards to `status` and probes the requested port.
    let res = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "--port", &port_str, "status"],
        None,
    );
    assert!(res.ok(), "{}", res.report());
    assert!(
        res.stdout.contains(&format!("127.0.0.1:{port}")),
        "{}",
        res.report()
    );
    assert!(res.stdout.contains("not running"), "{}", res.report());

    // Unsupported outer flags before status/stop exit 2 instead of silently dropping.
    let bad_status = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "--read-only", "status"],
        None,
    );
    assert_eq!(bad_status.code, Some(2), "{}", bad_status.report());
    assert!(
        bad_status.stderr.contains("--read-only"),
        "{}",
        bad_status.report()
    );

    let bad_stop = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "--db", &fx.db, "stop"],
        None,
    );
    assert_eq!(bad_stop.code, Some(2), "{}", bad_stop.report());
    assert!(bad_stop.stderr.contains("--db"), "{}", bad_stop.report());

    // Duplicate flag before and after subcommand exits 2.
    let dup = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "--port", &port_str, "status", "--port", &port_str],
        None,
    );
    assert_eq!(dup.code, Some(2), "{}", dup.report());
}

#[test]
fn unparseable_host_is_rejected_before_writing_daemon_state() {
    let fx = Fixture::new("serve-bad-host");
    let port_str = free_port().to_string();

    for args in [
        vec!["serve", "start", "--host", "localhost", "--port", &port_str],
        vec!["serve", "run", "--host", "localhost", "--port", &port_str],
        vec!["connect", "--host", "localhost", "--port", &port_str],
        vec![
            "serve",
            "restart",
            "--host",
            "localhost",
            "--port",
            &port_str,
        ],
    ] {
        let res = run_cairn(&fx.home, Some(&fx.ws), &[] as &[(&str, &str)], &args, None);
        assert_eq!(res.code, Some(2), "{args:?}: {}", res.report());
        assert!(
            res.stderr.contains("invalid bind host"),
            "{args:?}: {}",
            res.report()
        );
    }

    assert!(
        !fx.home.join("Library").join("LaunchAgents").exists(),
        "invalid host must fail before creating any LaunchAgents directory or plist"
    );
}

#[test]
fn unhealthy_daemon_fails_status_and_connect_and_drains_promptly_on_sigterm() {
    let fx = Fixture::new("serve-unhealthy");
    let port = free_port();
    let port_str = port.to_string();
    let missing_db = fx.ws.join("missing.kg");
    let missing_db_str = missing_db.to_string_lossy().into_owned();

    let cmd = cairn_command(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &[
            "serve",
            "run",
            "--db",
            &missing_db_str,
            "--host",
            "127.0.0.1",
            "--port",
            &port_str,
        ],
    );
    // The guard outlives the test on every platform; only the SIGTERM block reads it.
    #[cfg(unix)]
    let (mut daemon, payload) = start_daemon(&fx, cmd, port);
    #[cfg(not(unix))]
    let (_daemon, payload) = start_daemon(&fx, cmd, port);
    assert_eq!(payload["status"], "unhealthy", "{payload}");

    // `serve status` must classify an unhealthy live daemon as UNHEALTHY and exit 1.
    let status = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "status", "--port", &port_str],
        None,
    );
    assert_eq!(status.code, Some(1), "{}", status.report());
    assert!(
        status.stdout.contains("cairn daemon: UNHEALTHY"),
        "{}",
        status.report()
    );
    assert!(
        status.stdout.contains("status=unhealthy"),
        "{}",
        status.report()
    );

    // `connect` from another storeless workspace must not reuse `"unknown" == "unknown"`.
    let other_ws = fx.home.join("other-ws");
    std::fs::create_dir_all(&other_ws).expect("other ws");
    let connect = run_cairn(
        &fx.home,
        Some(&other_ws),
        &[] as &[(&str, &str)],
        &["connect", "--port", &port_str],
        None,
    );
    assert_eq!(connect.code, Some(1), "{}", connect.report());
    assert!(
        !connect.stdout.contains("already running"),
        "storeless foreign daemon must never be reused: {}",
        connect.report()
    );
    assert!(
        connect.stderr.contains("store_id unknown"),
        "mismatch must explain unknown store identity: {}",
        connect.report()
    );

    // SIGTERM must drain and exit cleanly well under the 5s shutdown budget.
    #[cfg(unix)]
    {
        let start = Instant::now();
        let signalled = Command::new("kill")
            .args(["-s", "TERM", &daemon.id().to_string()])
            .status()
            .expect("send SIGTERM")
            .success();
        assert!(signalled, "SIGTERM send failed");
        let exit = daemon
            .wait_exit(Duration::from_secs(3))
            .expect("daemon must exit promptly after SIGTERM");
        assert!(exit.success(), "SIGTERM exit status: {exit}");
        assert!(
            start.elapsed() < Duration::from_secs(3),
            "idle SIGTERM drain took {:?}",
            start.elapsed()
        );
    }
}

#[test]
fn serve_run_honors_cairn_read_only_env_and_persisted_api_key() {
    let fx = Fixture::new("serve-env-key");
    fx.build();
    let key = "persisted-test-token-42";
    std::fs::write(fx.home.join("mcp-api-key"), format!("{key}\n")).expect("write key");

    let port = free_port();
    let port_str = port.to_string();
    let cmd = cairn_command(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_READ_ONLY", "1")],
        &[
            "serve",
            "run",
            "--db",
            &fx.db,
            "--host",
            "127.0.0.1",
            "--port",
            &port_str,
        ],
    );
    let (_daemon, payload) = start_daemon(&fx, cmd, port);
    assert_eq!(payload["status"], "ok", "{payload}");
    assert_eq!(
        payload["read_only"], true,
        "CAIRN_READ_ONLY=1 must put serve run into read-only mode: {payload}"
    );

    // Authenticated /healthz returns the full db path, proving the persisted key is active.
    let authed = cairn_daemon::lifecycle::healthz_json_with_key(port, "127.0.0.1", Some(key))
        .expect("authed healthz");
    assert_eq!(
        authed["db"].as_str(),
        Some(fx.db.as_str()),
        "persisted CAIRN_HOME/mcp-api-key must authenticate serve run: {authed}"
    );

    // Unauthenticated /mcp must return 401 when the persisted key is active.
    let unauthed = cairn_query::http::request(
        "127.0.0.1",
        port,
        "POST",
        "/mcp",
        Some("{}"),
        &["Accept: application/json, text/event-stream"],
        Duration::from_secs(2),
    )
    .expect("unauthed mcp");
    assert_eq!(unauthed.status, 401);
}

#[test]
fn serve_stop_cleans_stale_pidfile_and_detects_surviving_daemon() {
    let fx = Fixture::new("serve-stop-bookkeeping");
    let port = free_port();
    let port_str = port.to_string();

    // Stale pidfile pointing at a dead PID must not show as UNHEALTHY or claim "stopped daemonized".
    let pf = fx.home.join(format!("mcp-daemon-{port}.pid"));
    std::fs::write(&pf, "99999999\n").expect("write stale pidfile");
    let plist = fx
        .home
        .join("Library")
        .join("LaunchAgents")
        .join(format!("dev.cairn.mcp.{port}.plist"));
    if cairn_daemon::lifecycle::is_macos() {
        std::fs::create_dir_all(plist.parent().expect("agents dir")).expect("agents dir");
        std::fs::write(&plist, "<plist/>").expect("seed plist");
    }

    let status = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "status", "--port", &port_str],
        None,
    );
    assert!(status.ok(), "{}", status.report());
    assert!(
        status.stdout.contains("cairn daemon: not running"),
        "stale pidfile must not report UNHEALTHY: {}",
        status.report()
    );
    assert!(
        status.stdout.contains("\n  daemon pid           None"),
        "{}",
        status.report()
    );

    let stop = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "stop", "--port", &port_str],
        None,
    );
    assert!(stop.ok(), "{}", stop.report());
    assert!(
        stop.stdout.contains("removed stale pidfile (pid 99999999)"),
        "{}",
        stop.report()
    );
    assert!(
        !stop.stdout.contains("stopped daemonized daemon"),
        "dead pid must not report as stopped: {}",
        stop.report()
    );
    assert!(!pf.exists(), "stale pidfile must be removed");
    if cairn_daemon::lifecycle::is_macos() {
        assert!(
            !plist.exists(),
            "durable stop must remove the LaunchAgent plist"
        );
    }

    // An unmanaged daemon serving another store on the same port stays alive across stop,
    // so the platform-neutral post-stop probe must fail with exit 1.
    let other_db = fx.home.join("other-store.kg");
    let other_db_str = other_db.to_string_lossy().into_owned();
    let cmd = cairn_command(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &[
            "serve",
            "run",
            "--db",
            &other_db_str,
            "--host",
            "127.0.0.1",
            "--port",
            &port_str,
        ],
    );
    let (_survivor, _) = start_daemon(&fx, cmd, port);

    let stop_fail = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["serve", "stop", "--port", &port_str],
        None,
    );
    assert_eq!(stop_fail.code, Some(1), "{}", stop_fail.report());
    assert!(
        stop_fail.stderr.contains("still running after stop"),
        "{}",
        stop_fail.report()
    );
}

#[test]
fn dashboard_port_zero_prints_bound_port_and_refuses_non_loopback() {
    let fx = Fixture::new("dashboard-launcher");

    let refused = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["dashboard", "--host", "0.0.0.0"],
        None,
    );
    assert_eq!(refused.code, Some(2), "{}", refused.report());

    let mut cmd = cairn_command(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &[
            "dashboard",
            "--db",
            &fx.db,
            "--host",
            "127.0.0.1",
            "--port",
            "0",
        ],
    );
    cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut guard = ChildGuard::new(cmd.spawn().expect("spawn dashboard"));
    let stderr = guard.take_stderr();
    let stdout = guard.take_stdout();
    let mut reader = BufReader::new(stdout);

    let mut first = String::new();
    let mut second = String::new();
    reader.read_line(&mut first).expect("banner line 1");
    reader.read_line(&mut second).expect("banner line 2");

    assert!(
        first.contains("http://127.0.0.1:") && !first.contains("http://127.0.0.1:0 "),
        "port 0 must print the actual bound ephemeral port: {first:?}"
    );
    assert!(
        second.contains("localhost-only") && !second.contains("read-only"),
        "default dashboard banner must not falsely claim read-only: {second:?}"
    );

    let mut warning = String::new();
    BufReader::new(stderr)
        .read_line(&mut warning)
        .expect("missing db warning");
    assert!(
        warning.starts_with("warning: db not found at "),
        "{warning:?}"
    );
}

#[test]
fn hooks_install_reports_accurate_headline_and_fails_on_blocked_repo() {
    let fx = Fixture::new("hooks-install-cli");
    let hooks_dir = fx.repo.join(".git").join("hooks");
    std::fs::create_dir_all(&hooks_dir).expect("hooks dir");
    std::fs::write(hooks_dir.join("post-commit"), "#!/bin/sh\necho user\n").expect("foreign hook");

    let ws_str = fx.ws.to_string_lossy().into_owned();
    let partial = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["hooks", "install", "--workspace", &ws_str],
        None,
    );
    assert!(partial.ok(), "{}", partial.report());
    assert!(
        partial
            .stdout
            .contains("repo: left post-commit untouched (existing non-cairn hook)"),
        "{}",
        partial.report()
    );
    assert!(
        partial
            .stdout
            .contains("Installed git hooks in 1 repo: repo"),
        "{}",
        partial.report()
    );
    assert!(
        !partial
            .stdout
            .contains("Installed post-commit and post-checkout hooks"),
        "partial install must not claim both hooks were installed: {}",
        partial.report()
    );

    let removed = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["hooks", "uninstall", "--workspace", &ws_str],
        None,
    );
    assert!(
        removed.stdout.contains("Removed hooks from 1 repo: repo"),
        "{}",
        removed.report()
    );

    // When both hooks are foreign, report nothing installed and exit 0.
    std::fs::write(hooks_dir.join("post-checkout"), "#!/bin/sh\necho user2\n")
        .expect("foreign checkout hook");
    let none = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[] as &[(&str, &str)],
        &["hooks", "install", "--workspace", &ws_str],
        None,
    );
    assert!(none.ok(), "{}", none.report());
    assert!(
        none.stdout
            .contains("No hooks installed; existing non-cairn hooks were left untouched"),
        "{}",
        none.report()
    );

    // Guard failure (unsafe repo name) must exit non-zero with an Error line on stderr.
    let bad_ws = fx.home.join("bad-hooks-ws");
    std::fs::create_dir_all(bad_ws.join("bad;repo").join(".git").join("hooks")).expect("bad repo");
    let bad_ws_str = bad_ws.to_string_lossy().into_owned();
    let failed = run_cairn(
        &fx.home,
        Some(&bad_ws),
        &[] as &[(&str, &str)],
        &["hooks", "install", "--workspace", &bad_ws_str],
        None,
    );
    assert_eq!(failed.code, Some(1), "{}", failed.report());
    assert!(failed.stderr.contains("error:"), "{}", failed.report());
}

#[test]
fn connect_reuses_same_store_and_reports_store_id_on_mismatch() {
    let fx = Fixture::new("connect-reuse-mismatch");
    fx.build();
    let port = free_port();
    let port_str = port.to_string();

    let cmd = cairn_command(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_DB", fx.db.as_str())],
        &[
            "serve",
            "run",
            "--db",
            &fx.db,
            "--host",
            "127.0.0.1",
            "--port",
            &port_str,
        ],
    );
    let (_daemon, payload) = start_daemon(&fx, cmd, port);
    assert_eq!(payload["status"], "ok", "{payload}");

    // Same store reuses cleanly with exit 0.
    let reused = run_cairn(
        &fx.home,
        Some(&fx.ws),
        &[("CAIRN_DB", fx.db.as_str())],
        &["connect", "--port", &port_str],
        None,
    );
    assert!(reused.ok(), "{}", reused.report());
    assert!(
        reused
            .stdout
            .contains(&format!("already running at http://127.0.0.1:{port}/mcp")),
        "{}",
        reused.report()
    );

    // Different store aborts with exit 1 and reports store_id rather than bare `.kg`.
    let other_ws = fx.home.join("ws-other");
    std::fs::create_dir_all(&other_ws).expect("other ws");
    let mismatch = run_cairn(
        &fx.home,
        Some(&other_ws),
        &[] as &[(&str, &str)],
        &["connect", "--port", &port_str],
        None,
    );
    assert_eq!(mismatch.code, Some(1), "{}", mismatch.report());
    assert!(
        mismatch.stderr.contains("store_id StoreId("),
        "mismatch must include store identity: {}",
        mismatch.report()
    );
}
