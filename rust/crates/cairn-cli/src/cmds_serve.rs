//! `cairn serve`: the serve group and daemon lifecycle.

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::time::Duration;

use cairn_daemon::lifecycle as lc;
use cairn_daemon::server::{DaemonConfig, serve_config};
use cairn_query::textfmt::title_bool;

use crate::store_paths;

/// Exit code of a hand-validated CLI usage error, matching clap.
const USAGE_ERROR: u8 = 2;
/// Maximum graceful-shutdown drain window on SIGINT/SIGTERM.
const DRAIN_TIMEOUT: Duration = Duration::from_secs(5);

pub struct ServeForegroundArgs {
    pub db: Option<String>,
    pub port: Option<u16>,
    pub read_only: Option<bool>,
    pub host: Option<String>,
    pub api_key: Option<String>,
    pub allow_writes: bool,
    pub compact: bool,
}

/// How `run_start` should resolve the daemon API key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StartApiKey {
    /// Resolve explicit > CAIRN_MCP_API_KEY > CAIRN_HOME/mcp-api-key.
    Resolve(Option<String>),
    /// Preserve the exact key (including intentional keyless `None`).
    Exact(Option<String>),
}

pub struct ServeStartArgs {
    pub db: Option<String>,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub read_only: Option<bool>,
    pub api_key: StartApiKey,
    /// Allow write tools on a keyless daemon.
    pub allow_writes: bool,
    pub compact: bool,
}

pub struct ServeStatusArgs {
    pub port: Option<u16>,
    pub host: Option<String>,
}

pub struct ServeRestartArgs {
    pub db: Option<String>,
    pub port: Option<u16>,
    pub host: Option<String>,
    pub read_only: Option<bool>,
    pub api_key: Option<String>,
    pub allow_writes: Option<bool>,
    pub compact: Option<bool>,
}

/// Resolve workspace/db/knowledge for `serve`, deriving `.knowledge` beside an explicit `--db`.
fn resolve_store_binding(db_override: Option<&str>) -> lc::StoreBinding {
    let store = store_paths::resolve_store(None);
    let Some(explicit_db) = db_override else {
        return lc::StoreBinding {
            workspace: store.workspace,
            db: store.db,
            knowledge: store.knowledge,
        };
    };
    let db = PathBuf::from(explicit_db);
    let has_knowledge_env = std::env::var_os("CAIRN_KNOWLEDGE").is_some_and(|v| !v.is_empty());
    let knowledge = if has_knowledge_env {
        store.knowledge
    } else {
        db.parent()
            .filter(|p| !p.as_os_str().is_empty())
            .map(|p| p.join(".knowledge"))
            .unwrap_or_else(|| PathBuf::from(".knowledge"))
    };
    lc::StoreBinding {
        workspace: store.workspace,
        db,
        knowledge,
    }
}

/// The daemon's boot guard: a storeless workspace still serves (healthz
/// unhealthy until the first build); a present-but-broken store fails fast.
fn boot_guard(db_path: &Path) -> Result<(), String> {
    let report = |message: String| Err(message);
    if !db_path.exists() {
        return Ok(());
    }
    let Ok(conn) = cairn_store::conn::open_read_only(db_path) else {
        return report(format!(
            "cairn: error: failed to check database: cannot open {}. \
             Fix: set CAIRN_HOME to the parent of the populated store \
             (default ~/.cairn), then run 'cairn init && cairn build' first.",
            db_path.display()
        ));
    };
    let has_symbols: bool = conn
        .query_row(
            "SELECT COUNT(*) > 0 FROM sqlite_master WHERE type='table' AND name='symbols'",
            [],
            |row| row.get(0),
        )
        .unwrap_or(false);
    if !has_symbols {
        return report(
            "cairn: error: database is missing the 'symbols' table. \
             Run 'cairn init && cairn build' first."
                .to_string(),
        );
    }
    Ok(())
}

fn local_timestamp() -> String {
    // The daemon log's "[YYYY-MM-DD HH:MM:SS]" prefix; UTC so it stays sortable.
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    cairn_build::timefmt::iso_from_epoch(now.as_secs() as i64, 0)[..19].replace('T', " ")
}

/// Refuse a removed --transport value, naming the HTTP daemon URL and connect.
pub fn refuse_removed_transport(port: Option<u16>, host: Option<&str>) -> ExitCode {
    let url = lc::mcp_url(
        port.unwrap_or(lc::DEFAULT_PORT),
        host.unwrap_or(lc::DEFAULT_HOST),
    );
    println!("cairn: error: --transport is removed; cairn serves streamable HTTP at {url}.");
    println!("Run `cairn connect` to start or reuse the daemon and print its URL.");
    ExitCode::FAILURE
}

/// Run the HTTP MCP server daemon in the foreground.
pub fn run_foreground(args: ServeForegroundArgs) -> ExitCode {
    let binding = resolve_store_binding(args.db.as_deref());
    if let Err(message) = boot_guard(&binding.db) {
        let ts = local_timestamp();
        eprintln!("[{ts}] {message}");
        return ExitCode::FAILURE;
    }
    let host = args.host.unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let port = args.port.unwrap_or(lc::DEFAULT_PORT);
    let bind = match lc::parse_bind_addr(&host, port) {
        Ok(bind) => bind,
        Err(e) => {
            eprintln!("cairn: error: {e}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let read_only = args
        .read_only
        .unwrap_or_else(|| crate::display::env_flag("CAIRN_READ_ONLY"));
    let config = DaemonConfig {
        db_path: binding.db,
        workspace: binding.workspace,
        knowledge_path: binding.knowledge,
        read_only,
        api_key: cairn_daemon::auth::resolve_daemon_api_key(args.api_key.as_deref()),
        allow_writes: args.allow_writes,
        compact: args.compact,
        flow_confirmed: Some(crate::agent_install::flow_skill_hook),
    };
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            eprintln!("cairn: error: {e}");
            return ExitCode::FAILURE;
        }
    };
    let served = runtime.block_on(async move {
        match serve_config(config, bind).await {
            Ok((_addr, handle)) => {
                // Drain on stop signals: in-flight calls and bundle writes
                // finish before exit. SIGTERM is the launchctl-unload signal
                // (Unix); Windows serves stop via ctrl_c.
                #[cfg(unix)]
                {
                    let sigterm = async {
                        let mut sig = tokio::signal::unix::signal(
                            tokio::signal::unix::SignalKind::terminate(),
                        )
                        .expect("SIGTERM handler");
                        sig.recv().await;
                    };
                    tokio::select! {
                        _ = tokio::signal::ctrl_c() => {}
                        _ = sigterm => {}
                    }
                }
                #[cfg(not(unix))]
                let _ = tokio::signal::ctrl_c().await;
                let _ = handle.shutdown(DRAIN_TIMEOUT).await;
                true
            }
            Err(e) => {
                eprintln!("cairn: error: {e}");
                false
            }
        }
    });
    if served {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}

/// Start the persistent shared HTTP daemon; idempotent.
pub fn run_start(args: ServeStartArgs) -> ExitCode {
    let (d_port, d_host) = lc::daemon_bind();
    let port = args.port.or(d_port).unwrap_or(lc::DEFAULT_PORT);
    let host = args
        .host
        .or(d_host)
        .unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let bind = match lc::parse_bind_addr(&host, port) {
        Ok(bind) => bind,
        Err(e) => {
            eprintln!("cairn: error: {e}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let host = bind.ip().to_string();
    let api_key = match args.api_key {
        StartApiKey::Resolve(explicit) => {
            cairn_daemon::auth::resolve_daemon_api_key(explicit.as_deref())
        }
        StartApiKey::Exact(exact) => exact.filter(|k| !k.is_empty()),
    };
    let read_only = args
        .read_only
        .unwrap_or_else(|| crate::display::env_flag("CAIRN_READ_ONLY"));
    let binding = resolve_store_binding(args.db.as_deref());
    match lc::ensure_daemon_running(&lc::StartDaemonOptions {
        port,
        host: &host,
        api_key: api_key.as_deref(),
        allow_writes: args.allow_writes,
        read_only,
        compact: args.compact,
        store: &binding,
    }) {
        Ok((pid, url, started)) => {
            if started {
                println!("cairn daemon started (pid {}) at {url}", pid_display(pid));
            } else {
                println!(
                    "cairn daemon already running (pid {}) at {url}",
                    pid_display(pid)
                );
            }
            println!("  logs: {}", lc::daemon_log_path().display());
            if lc::is_macos() {
                println!(
                    "  auto-restarts on crash; starts at login. Stop with `cairn serve stop`."
                );
            } else {
                println!("  Stop with `cairn serve stop`.");
            }
            ExitCode::SUCCESS
        }
        Err(e) => {
            eprintln!(
                "ERROR: {e}. Check the daemon log: {}",
                lc::daemon_log_path().display()
            );
            ExitCode::FAILURE
        }
    }
}

fn pid_display(pid: Option<u32>) -> String {
    pid.map(|p| p.to_string())
        .unwrap_or_else(|| "None".to_string())
}

/// Remove `plist` only when launchd unload succeeded or the label is no longer loaded.
fn remove_plist_if_unloaded(
    plist: &Path,
    unload_ok: bool,
    still_loaded: bool,
) -> Result<(), String> {
    if !unload_ok && still_loaded {
        return Ok(());
    }
    if plist.exists() {
        std::fs::remove_file(plist)
            .map_err(|e| format!("could not remove {}: {e}", plist.display()))?;
    }
    Ok(())
}

/// Stop the shared HTTP daemon and kill stray `cairn serve` processes.
pub fn run_stop() -> ExitCode {
    run_stop_at(None, None)
}

/// Stop the managed HTTP daemon for `(host, port)` (or the discovered bind when omitted).
pub fn run_stop_at(port_arg: Option<u16>, host_arg: Option<String>) -> ExitCode {
    let store = store_paths::resolve_store(None);
    let (d_port, d_host) = if port_arg.is_none() && host_arg.is_none() {
        lc::daemon_bind()
    } else {
        (None, None)
    };
    let port = port_arg.or(d_port).unwrap_or(lc::DEFAULT_PORT);
    let host = host_arg
        .or(d_host)
        .unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let bind = match lc::parse_bind_addr(&host, port) {
        Ok(bind) => bind,
        Err(e) => {
            eprintln!("cairn: error: {e}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let host = bind.ip().to_string();
    let label = lc::label_for(&host, port);
    let plist = lc::plist_path_for(&host, port);
    let pf = lc::pidfile_path_for(&host, port);
    let mut stop_error: Option<String> = None;

    if lc::is_macos() {
        let (unload_ok, still_loaded) = if lc::is_loaded_label(&label) {
            match lc::unload_for(&label, &plist) {
                Ok(()) => {
                    println!("unloaded LaunchAgent (launchd sent SIGTERM)");
                    (true, false)
                }
                Err(e) => {
                    // A launchctl failure must not skip the pidfile/stray cleanup below.
                    stop_error = Some(e.clone());
                    eprintln!("ERROR: {e}");
                    (false, lc::is_loaded_label(&label))
                }
            }
        } else {
            println!("LaunchAgent not loaded");
            (true, false)
        };
        if let Err(msg) = remove_plist_if_unloaded(&plist, unload_ok, still_loaded) {
            eprintln!("ERROR: {msg}");
            if stop_error.is_none() {
                stop_error = Some(msg);
            }
        }
    }

    if let Some(pid) = lc::pidfile_pid_at(&pf) {
        let outcome = lc::terminate_pid(
            pid,
            lc::TERM_WAIT_TIMEOUT,
            Some(&lc::is_cairn_serve_cmdline),
        );
        let _ = std::fs::remove_file(&pf);
        match outcome {
            lc::TerminateOutcome::Terminated | lc::TerminateOutcome::Killed => {
                println!("stopped daemonized daemon (pid {pid})");
            }
            lc::TerminateOutcome::NotSignalled => {
                println!("removed stale pidfile (pid {pid})");
            }
            lc::TerminateOutcome::StillAlive => {
                let msg = format!("daemon pid {pid} is still running after SIGKILL");
                eprintln!("ERROR: {msg}");
                if stop_error.is_none() {
                    stop_error = Some(msg);
                }
            }
        }
    }

    let strays = lc::find_strays(&store.db);
    if !strays.is_empty() {
        println!(
            "killing {} stray cairn serve process(es): {:?}",
            strays.len(),
            strays
        );
        lc::sweep_strays(&store.db, false);
    }

    std::thread::sleep(Duration::from_millis(500));
    if stop_error.is_some() {
        return ExitCode::FAILURE;
    }
    let still_loaded = lc::is_macos() && lc::is_loaded_label(&label);
    let still_pid = lc::live_pidfile_pid_at(&pf).is_some();
    let still_serving = lc::healthz_json(port, &host)
        .is_some_and(|payload| payload.get("impl").is_some() || payload.get("store_id").is_some());
    if still_loaded || still_pid || still_serving {
        eprintln!("ERROR: the daemon is still running after stop; check `cairn serve status`.");
        return ExitCode::FAILURE;
    }
    println!("stopped.");
    ExitCode::SUCCESS
}

/// Show daemon health: managed state, pid, healthz, strays, DB lock holders.
pub fn run_status(args: ServeStatusArgs) -> ExitCode {
    let store = store_paths::resolve_store(None);

    // An unpassed option defers to the port/host the daemon was started with,
    // so a custom-port daemon is not probed (and reported UNHEALTHY) on the
    // default port.
    let (d_port, d_host) = lc::daemon_bind();
    let port = args.port.or(d_port).unwrap_or(lc::DEFAULT_PORT);
    let host = args
        .host
        .or(d_host)
        .unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let host = lc::parse_bind_addr(&host, port)
        .map(|bind| bind.ip().to_string())
        .unwrap_or(host);

    let label = lc::label_for(&host, port);
    let loaded = lc::is_loaded_label(&label);
    let pid = lc::running_pid_for_label(&label).or_else(|| lc::live_pidfile_pid_for(&host, port));
    let payload = lc::healthz_json(port, &host);
    let responds = payload.as_ref().is_some_and(lc::healthz_payload_ok);
    let healthz_status = payload
        .as_ref()
        .and_then(|p| p.get("status"))
        .and_then(serde_json::Value::as_str);
    let strays = lc::find_strays(&store.db);
    let db_holders = lc::db_holder_identities(&store.db);

    let inputs = StatusInputs {
        loaded,
        pid,
        responds,
        healthz_status,
        port,
        host: &host,
        strays: &strays,
        db_holders: &db_holders,
    };
    let health = status_classification(&inputs);
    for line in status_lines(inputs) {
        println!("{line}");
    }
    if health == "UNHEALTHY" {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    }
}

pub struct StatusInputs<'a> {
    pub loaded: bool,
    pub pid: Option<u32>,
    pub responds: bool,
    pub healthz_status: Option<&'a str>,
    pub port: u16,
    pub host: &'a str,
    pub strays: &'a [u32],
    pub db_holders: &'a [String],
}

/// Classify daemon health from live probe inputs.
fn status_classification(inputs: &StatusInputs<'_>) -> &'static str {
    let healthy = inputs.responds && inputs.healthz_status.unwrap_or("ok") == "ok";
    if healthy && inputs.strays.is_empty() {
        "HEALTHY"
    } else if inputs.pid.is_none()
        && !inputs.loaded
        && !inputs.responds
        && inputs.healthz_status.is_none()
        && inputs.strays.is_empty()
    {
        "not running"
    } else {
        "UNHEALTHY"
    }
}

/// The exact status report lines, factored for the contract test.
pub fn status_lines(inputs: StatusInputs<'_>) -> Vec<String> {
    let health = status_classification(&inputs);
    let healthz_display = match (inputs.responds, inputs.healthz_status) {
        (true, _) => title_bool(true).to_string(),
        (false, Some(status)) => format!("{} (status={status})", title_bool(false)),
        (false, None) => title_bool(false).to_string(),
    };
    let mut lines = vec![
        format!("cairn daemon: {health}"),
        format!("  LaunchAgent loaded : {}", title_bool(inputs.loaded)),
        format!("  daemon pid         : {}", pid_display(inputs.pid)),
        format!(
            "  healthz responds   : {healthz_display}  ({})",
            lc::mcp_url(inputs.port, inputs.host)
        ),
        format!(
            "  stray cairn serve pids: {}",
            if inputs.strays.is_empty() {
                "none".to_string()
            } else {
                format!("{:?}", inputs.strays)
            }
        ),
        format!(
            "  DB lock holders    : {}",
            if inputs.db_holders.is_empty() {
                "none".to_string()
            } else {
                format!("{:?}", inputs.db_holders)
            }
        ),
    ];
    if lc::is_macos() {
        lines.push(format!(
            "  plist              : {}",
            lc::plist_path_for(inputs.host, inputs.port).display()
        ));
    }
    lines.push(format!(
        "  log                : {}",
        lc::daemon_log_path().display()
    ));
    if !inputs.strays.is_empty() {
        lines.push("  -> run `cairn serve stop` to kill strays".to_string());
    }
    lines
}

/// Stop then start the daemon, preserving key and mode flags from the running config.
pub fn run_restart(args: ServeRestartArgs) -> ExitCode {
    let (d_port, d_host) = lc::daemon_bind();
    let port = args.port.or(d_port).unwrap_or(lc::DEFAULT_PORT);
    let host = args
        .host
        .clone()
        .or(d_host)
        .unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let bind = match lc::parse_bind_addr(&host, port) {
        Ok(bind) => bind,
        Err(e) => {
            eprintln!("cairn: error: {e}");
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let host = bind.ip().to_string();
    let previous = lc::daemon_config_for(&host, port);
    let start_args = restart_start_args(port, host.clone(), &args, previous.as_ref());
    // A failed stop must not leave the daemon down: start reuses a healthy
    // daemon or cycles a wedged one.
    let _ = run_stop_at(Some(port), Some(host));
    run_start(start_args)
}

/// Compose `run_start` inputs for `serve restart`, preserving prior key and mode unless overridden.
fn restart_start_args(
    port: u16,
    host: String,
    args: &ServeRestartArgs,
    previous: Option<&lc::ManagedDaemonConfig>,
) -> ServeStartArgs {
    let api_key = match (&args.api_key, previous) {
        (Some(explicit), _) if !explicit.is_empty() => StartApiKey::Exact(Some(explicit.clone())),
        (Some(_), _) => StartApiKey::Exact(None),
        (None, Some(prev)) => StartApiKey::Exact(prev.api_key.clone()),
        (None, None) => StartApiKey::Resolve(None),
    };
    ServeStartArgs {
        db: args
            .db
            .clone()
            .or_else(|| previous.and_then(|p| p.db.clone())),
        port: Some(port),
        host: Some(host),
        read_only: args.read_only.or_else(|| previous.map(|p| p.read_only)),
        api_key,
        allow_writes: args
            .allow_writes
            .unwrap_or_else(|| previous.is_some_and(|p| p.allow_writes)),
        compact: args
            .compact
            .unwrap_or_else(|| previous.is_some_and(|p| p.compact)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn empty_restart_args() -> ServeRestartArgs {
        ServeRestartArgs {
            db: None,
            port: None,
            host: None,
            read_only: None,
            api_key: None,
            allow_writes: None,
            compact: None,
        }
    }

    #[test]
    fn restart_carries_the_client_key_when_no_prior_config_exists() {
        let _env = crate::test_env::EnvScope::new("serve-restart-key");
        let saved = std::env::var_os("CAIRN_MCP_API_KEY");
        // SAFETY: EnvScope holds the env lock for the rest of this test.
        unsafe {
            std::env::set_var("CAIRN_MCP_API_KEY", "restart-env-key");
        }
        let args = restart_start_args(9876, "127.0.0.1".to_string(), &empty_restart_args(), None);
        assert_eq!(args.port, Some(9876));
        assert_eq!(args.host.as_deref(), Some("127.0.0.1"));
        assert_eq!(args.api_key, StartApiKey::Resolve(None));
        assert!(!args.allow_writes, "cold restart must not force writes on");
        let resolved = cairn_daemon::auth::resolve_daemon_api_key(None);
        assert_eq!(resolved.as_deref(), Some("restart-env-key"));
        // SAFETY: still under the EnvScope lock.
        unsafe {
            match saved {
                Some(value) => std::env::set_var("CAIRN_MCP_API_KEY", value),
                None => std::env::remove_var("CAIRN_MCP_API_KEY"),
            }
        }
    }

    #[test]
    fn restart_preserves_prior_key_and_write_posture() {
        let prior_keyed = lc::ManagedDaemonConfig {
            port: Some(9877),
            host: Some("0.0.0.0".to_string()),
            api_key: Some("explicit-k1".to_string()),
            allow_writes: false,
            read_only: true,
            compact: true,
            db: Some("/custom/store.kg".to_string()),
        };
        let args = restart_start_args(
            9877,
            "0.0.0.0".to_string(),
            &empty_restart_args(),
            Some(&prior_keyed),
        );
        assert_eq!(
            args.api_key,
            StartApiKey::Exact(Some("explicit-k1".to_string()))
        );
        assert!(!args.allow_writes);
        assert_eq!(args.read_only, Some(true));
        assert!(args.compact);
        assert_eq!(args.db.as_deref(), Some("/custom/store.kg"));

        let prior_keyless = lc::ManagedDaemonConfig {
            port: Some(9876),
            host: Some("127.0.0.1".to_string()),
            api_key: None,
            allow_writes: false,
            read_only: false,
            compact: false,
            db: None,
        };
        let args = restart_start_args(
            9876,
            "127.0.0.1".to_string(),
            &empty_restart_args(),
            Some(&prior_keyless),
        );
        assert_eq!(args.api_key, StartApiKey::Exact(None));
        assert!(!args.allow_writes);

        // Explicit empty --api-key "" maps to keyless None rather than preserving Some("").
        let mut clear_key = empty_restart_args();
        clear_key.api_key = Some(String::new());
        let args = restart_start_args(9877, "0.0.0.0".to_string(), &clear_key, Some(&prior_keyed));
        assert_eq!(args.api_key, StartApiKey::Exact(None));
    }

    #[test]
    fn remove_plist_if_unloaded_preserves_loaded_plist_on_unload_failure() {
        let dir = std::env::temp_dir().join(format!(
            "cairn-serve-plist-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        let plist = dir.join("dev.cairn.mcp.9877.plist");
        std::fs::write(&plist, "<plist/>").expect("seed");

        remove_plist_if_unloaded(&plist, false, true).expect("preserve");
        assert!(
            plist.exists(),
            "plist must remain when unload failed and job is still loaded"
        );

        remove_plist_if_unloaded(&plist, false, false).expect("unlink unloaded");
        assert!(
            !plist.exists(),
            "plist should be removed when job is no longer loaded"
        );

        std::fs::write(&plist, "<plist/>").expect("reseed");
        remove_plist_if_unloaded(&plist, true, false).expect("unlink ok");
        assert!(!plist.exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn inputs<'a>(
        loaded: bool,
        pid: Option<u32>,
        responds: bool,
        healthz_status: Option<&'a str>,
        strays: &'a [u32],
        holders: &'a [String],
    ) -> StatusInputs<'a> {
        StatusInputs {
            loaded,
            pid,
            responds,
            healthz_status,
            port: 9876,
            host: "127.0.0.1",
            strays,
            db_holders: holders,
        }
    }

    #[test]
    fn status_health_classification() {
        // HEALTHY: responding ok, no strays.
        let lines = status_lines(inputs(true, Some(7), true, Some("ok"), &[], &[]));
        assert_eq!(lines[0], "cairn daemon: HEALTHY");
        // not running: no pid, not loaded, not responding, no strays.
        let lines = status_lines(inputs(false, None, false, None, &[], &[]));
        assert_eq!(lines[0], "cairn daemon: not running");
        // UNHEALTHY: loaded but not responding.
        let lines = status_lines(inputs(true, None, false, None, &[], &[]));
        assert_eq!(lines[0], "cairn daemon: UNHEALTHY");
        // UNHEALTHY: foreground daemon answering 200 with status="unhealthy".
        let lines = status_lines(inputs(false, None, false, Some("unhealthy"), &[], &[]));
        assert_eq!(lines[0], "cairn daemon: UNHEALTHY");
        assert!(
            lines[3].contains("False (status=unhealthy)"),
            "{}",
            lines[3]
        );
        // UNHEALTHY: responding but strays present.
        let lines = status_lines(inputs(true, Some(7), true, Some("ok"), &[42], &[]));
        assert_eq!(lines[0], "cairn daemon: UNHEALTHY");
    }

    #[test]
    fn status_lines_match_the_report_shape() {
        let lines = status_lines(inputs(
            false,
            None,
            false,
            None,
            &[42, 43],
            &["cairn(7)".to_string()],
        ));
        assert_eq!(lines[0], "cairn daemon: UNHEALTHY");
        assert_eq!(lines[1], "  LaunchAgent loaded : False");
        assert_eq!(lines[2], "  daemon pid         : None");
        assert_eq!(
            lines[3],
            "  healthz responds   : False  (http://127.0.0.1:9876/mcp)"
        );
        assert_eq!(lines[4], "  stray cairn serve pids: [42, 43]");
        assert_eq!(lines[5], "  DB lock holders    : [\"cairn(7)\"]");
        assert!(
            lines
                .last()
                .is_some_and(|l| l.contains("cairn serve stop` to kill strays"))
        );
    }

    #[test]
    fn boot_guard_requires_a_symbols_table() {
        let dir = std::env::temp_dir().join(format!(
            "cairn-serve-guard-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .expect("clock")
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).expect("dir");
        // A storeless workspace still serves (healthz unhealthy until the
        // first build), so the guard must pass a missing store through.
        let missing = dir.join("missing.kg");
        assert!(
            boot_guard(&missing).is_ok(),
            "missing store must not block serve"
        );
        // A non-store file: fail fast with the remediation line (SQLite
        // opens lazily, so garbage surfaces as the symbols-table refusal).
        let garbage = dir.join("garbage.kg");
        std::fs::write(&garbage, b"not sqlite").expect("garbage");
        let error = boot_guard(&garbage).expect_err("garbage store must fail");
        assert!(error.contains("cairn init && cairn build"), "{error}");
        // A store without the symbols table is refused.
        let empty = dir.join("empty.kg");
        let conn = cairn_store::conn::open_writable(&empty).expect("open");
        conn.execute_batch("CREATE TABLE user_data (x INTEGER);")
            .expect("table");
        drop(conn);
        let error = boot_guard(&empty).expect_err("no symbols table");
        assert_eq!(
            error,
            "cairn: error: database is missing the 'symbols' table. Run 'cairn init && cairn build' first."
        );
        // The spike fixture store passes the guard.
        let spike = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../../rust/golden/spike/search-store.kg");
        if spike.exists() {
            assert!(
                boot_guard(&spike).is_ok(),
                "populated store passes the guard"
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn local_timestamp_has_the_log_shape() {
        let ts = local_timestamp();
        assert_eq!(ts.len(), 19, "{ts}");
        assert_eq!(ts.as_bytes()[10], b' ', "{ts}");
        assert_eq!(ts.as_bytes()[4], b'-', "{ts}");
    }
}
