//! `cairn connect`: start or reuse the shared HTTP daemon and print its MCP URL.

use std::process::ExitCode;
use std::time::Duration;

use cairn_daemon::lifecycle as lc;
use serde_json::Value;

use crate::store_paths;
use crate::ui;

// Covers the daemon start lock (120s) plus the unhealthy-wait window.
const LOCK_WAIT: Duration = Duration::from_secs(150);
const LOCK_POLL: Duration = Duration::from_millis(50);
/// Exit code of a hand-validated CLI usage error, matching clap.
const USAGE_ERROR: u8 = 2;

pub struct ConnectArgs {
    pub port: Option<u16>,
    pub host: Option<String>,
    pub impl_: Option<String>,
}

enum ReuseDecision {
    Reuse,
    /// Same store, stale binary: stop it and start this one.
    VersionStale,
    /// Same store, current binary, but `/healthz` reports unhealthy.
    Unhealthy,
    Mismatch,
    NotRunning,
}

fn known_store_id(id: &str) -> bool {
    !id.is_empty() && id != "unknown"
}

fn describe_served_store(payload: &Value) -> String {
    let db = payload
        .get("db")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    let store_id = payload
        .get("store_id")
        .and_then(Value::as_str)
        .filter(|s| !s.is_empty());
    match (db, store_id) {
        (Some(path), _) if path.contains('/') || path.contains('\\') => path.to_string(),
        (Some(name), Some(id)) if known_store_id(id) => format!("{name} (store_id {id})"),
        (None, Some(id)) if known_store_id(id) => format!("store {id}"),
        (Some(name), Some("unknown")) => format!("{name} (store_id unknown)"),
        (Some(name), _) => name.to_string(),
        _ => "an unidentified store".to_string(),
    }
}

/// Reuse-guard verdict for one healthz payload: store identity, version, and health.
fn reuse_decision(
    payload: Option<&Value>,
    my_store_id: &str,
    my_db: &str,
    daemon_url: &str,
) -> ReuseDecision {
    let Some(payload) = payload else {
        return ReuseDecision::NotRunning;
    };
    let same_store_id = known_store_id(my_store_id)
        && payload
            .get("store_id")
            .and_then(Value::as_str)
            .is_some_and(|served| known_store_id(served) && served == my_store_id);
    let same_db = payload
        .get("db")
        .and_then(Value::as_str)
        .is_some_and(|served| !served.is_empty() && served == my_db);
    if !(same_store_id || same_db) {
        let shown = describe_served_store(payload);
        ui::error(&format!(
            "the daemon at {daemon_url} serves {shown}, not this \
             workspace's ({my_db}). Stop it with `cairn serve stop`, or pass \
             --port to start a dedicated daemon."
        ));
        return ReuseDecision::Mismatch;
    }
    let version = payload.get("version").and_then(Value::as_str);
    if version != Some(env!("CARGO_PKG_VERSION")) {
        return ReuseDecision::VersionStale;
    }
    let status_ok = payload.get("status").and_then(Value::as_str) == Some("ok");
    let store_unreachable = payload.get("store_reachable") == Some(&Value::Bool(false));
    if !status_ok || store_unreachable {
        ui::error(&format!(
            "the daemon at {daemon_url} is unhealthy (store unreachable); \
             run `cairn index` or restart with `cairn serve restart`."
        ));
        return ReuseDecision::Unhealthy;
    }
    ReuseDecision::Reuse
}

fn try_reuse(port: u16, host: &str) -> ReuseDecision {
    let store = store_paths::resolve_store(None);
    let mine = store.db.to_string_lossy().into_owned();
    let my_store_id = match cairn_store::swap::store_id(&store.db) {
        Some(id) => format!("{id:?}"),
        None => "unknown".to_string(),
    };
    let daemon_url = lc::mcp_url(port, host);
    let key = cairn_daemon::auth::client_key();
    reuse_decision(
        lc::healthz_json_with_key(port, host, key.as_deref()).as_ref(),
        &my_store_id,
        &mine,
        &daemon_url,
    )
}

fn report(url: &str, started: bool, pid: Option<u32>) {
    if started {
        let pid_part = pid
            .filter(|p| *p != 0)
            .map(|p| format!(" (pid {p})"))
            .unwrap_or_default();
        println!("cairn daemon started{pid_part} at {url}");
    } else {
        println!("cairn daemon already running at {url}");
    }
}

/// Start or reuse the shared HTTP daemon and print its MCP URL.
pub fn run(args: ConnectArgs) -> ExitCode {
    let (d_port, d_host) = lc::daemon_bind();
    let port = args.port.or(d_port).unwrap_or(lc::DEFAULT_PORT);
    let host = args
        .host
        .or(d_host)
        .unwrap_or_else(|| lc::DEFAULT_HOST.to_string());
    let bind = match lc::parse_bind_addr(&host, port) {
        Ok(bind) => bind,
        Err(e) => {
            ui::error(&e.to_string());
            return ExitCode::from(USAGE_ERROR);
        }
    };
    let host = bind.ip().to_string();

    // A mismatch or unhealthy daemon aborts: never fall through to a start
    // sequence against a foreign or broken daemon. A stale binary is stopped
    // here so the start sequence below launches this one.
    match try_reuse(port, &host) {
        ReuseDecision::Reuse => {
            report(&lc::mcp_url(port, &host), false, None);
            return ExitCode::SUCCESS;
        }
        ReuseDecision::VersionStale => {
            ui::warning("stale daemon; restarting.");
            let _ = crate::cmds_serve::run_stop_at(Some(port), Some(host.clone()));
        }
        ReuseDecision::Mismatch | ReuseDecision::Unhealthy => return ExitCode::FAILURE,
        ReuseDecision::NotRunning => {}
    }
    let lockfile = lc::connect_lockfile_path_for(&host, port);
    let lock = match lc::lockfile_guard(&lockfile, LOCK_WAIT, LOCK_POLL) {
        Ok(lock) => lock,
        Err(_) => {
            ui::error(&format!(
                "timed out after {}s waiting for the connect start lock \
                 ({}); retry after the other connect finishes.",
                LOCK_WAIT.as_secs(),
                lockfile.display()
            ));
            return ExitCode::FAILURE;
        }
    };
    let _guard = lock;
    match try_reuse(port, &host) {
        ReuseDecision::Reuse => {
            report(&lc::mcp_url(port, &host), false, None);
            return ExitCode::SUCCESS;
        }
        ReuseDecision::VersionStale => {
            ui::warning("stale daemon; restarting.");
            let _ = crate::cmds_serve::run_stop_at(Some(port), Some(host.clone()));
        }
        ReuseDecision::Mismatch | ReuseDecision::Unhealthy => return ExitCode::FAILURE,
        ReuseDecision::NotRunning => {}
    }
    let store = store_paths::resolve_store(None);
    lc::sweep_strays(&store.db, true);
    let api_key = cairn_daemon::auth::client_key();
    let binding = lc::StoreBinding {
        workspace: store.workspace,
        db: store.db,
        knowledge: store.knowledge,
    };
    match lc::ensure_daemon_running(&lc::StartDaemonOptions {
        port,
        host: &host,
        api_key: api_key.as_deref(),
        allow_writes: true,
        read_only: crate::display::env_flag("CAIRN_READ_ONLY"),
        compact: false,
        store: &binding,
    }) {
        Ok((pid, url, started)) => {
            report(&url, started, pid);
            ExitCode::SUCCESS
        }
        Err(e) => {
            ui::error(&format!(
                "{e}. Check the daemon log: {}",
                ui::whole(lc::daemon_log_path().display())
            ));
            ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn reuse_guard_matrix() {
        let mine = "/home/.cairn/abc/.kg";
        let url = "http://127.0.0.1:9876/mcp";
        let my_id = "StoreId(1, 2)";
        let version = env!("CARGO_PKG_VERSION");
        // No daemon -> start path.
        assert!(matches!(
            reuse_decision(None, my_id, mine, url),
            ReuseDecision::NotRunning
        ));
        // Healthy daemon serving this store by id, matching version -> reuse.
        assert!(matches!(
            reuse_decision(
                Some(&json!({"status": "ok", "store_id": my_id, "version": version})),
                my_id,
                mine,
                url
            ),
            ReuseDecision::Reuse
        ));
        // Old daemon: db-path identity, no version -> restart.
        assert!(matches!(
            reuse_decision(Some(&json!({"db": mine})), my_id, mine, url),
            ReuseDecision::VersionStale
        ));
        // Matching store by full db path with the current version -> reuse.
        assert!(matches!(
            reuse_decision(
                Some(&json!({"status": "ok", "db": mine, "version": version})),
                my_id,
                mine,
                url
            ),
            ReuseDecision::Reuse
        ));
        // Version drift on the same store -> restart, not mismatch.
        assert!(matches!(
            reuse_decision(
                Some(&json!({"status": "ok", "store_id": my_id, "version": "0.0.1"})),
                my_id,
                mine,
                url
            ),
            ReuseDecision::VersionStale
        ));
        // Foreign store -> mismatch.
        assert!(matches!(
            reuse_decision(
                Some(&json!({"status": "ok", "store_id": "StoreId(9, 9)", "version": version})),
                my_id,
                mine,
                url
            ),
            ReuseDecision::Mismatch
        ));
        // Unknown store_id on both sides must never match without a full db path match.
        assert!(matches!(
            reuse_decision(
                Some(
                    &json!({"status": "unhealthy", "db": ".kg", "store_id": "unknown", "version": version})
                ),
                "unknown",
                mine,
                url
            ),
            ReuseDecision::Mismatch
        ));
        // Matching store whose healthz reports unhealthy -> Unhealthy, never Reuse.
        assert!(matches!(
            reuse_decision(
                Some(
                    &json!({"status": "unhealthy", "store_reachable": false, "store_id": my_id, "version": version})
                ),
                my_id,
                mine,
                url
            ),
            ReuseDecision::Unhealthy
        ));
        // Authenticated full db path identifies a storeless workspace accurately.
        assert!(matches!(
            reuse_decision(
                Some(
                    &json!({"status": "unhealthy", "store_reachable": false, "db": mine, "store_id": "unknown", "version": version})
                ),
                "unknown",
                mine,
                url
            ),
            ReuseDecision::Unhealthy
        ));
    }

    #[test]
    fn mismatch_description_names_full_path_or_store_id() {
        assert_eq!(
            describe_served_store(&json!({"db": "/other/store/.kg", "store_id": "StoreId(1, 2)"})),
            "/other/store/.kg"
        );
        assert_eq!(
            describe_served_store(&json!({"db": ".kg", "store_id": "StoreId(9, 9)"})),
            ".kg (store_id StoreId(9, 9))"
        );
        assert_eq!(
            describe_served_store(&json!({"db": ".kg", "store_id": "unknown"})),
            ".kg (store_id unknown)"
        );
        assert_eq!(describe_served_store(&json!({})), "an unidentified store");
    }
}
