//! `cairn dashboard`: loopback-only web dashboard.

use std::net::{IpAddr, SocketAddr};
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::ui;

pub struct DashboardArgs {
    pub db: Option<String>,
    pub host: String,
    pub port: u16,
}

/// True when `host` is a loopback name or address (the dashboard is localhost-only).
pub fn is_loopback_host(host: &str) -> bool {
    if host.eq_ignore_ascii_case("localhost") {
        return true;
    }
    host.trim_matches(['[', ']'])
        .parse::<IpAddr>()
        .map(|ip| ip.is_loopback())
        .unwrap_or(false)
}

/// Resolve `(db, knowledge)` for the dashboard, deriving `.knowledge` beside an explicit `--db`.
fn resolve_store_paths(db: Option<&str>) -> (PathBuf, PathBuf) {
    match db {
        Some(explicit) => {
            let db_path = PathBuf::from(explicit);
            let knowledge = std::env::var_os("CAIRN_KNOWLEDGE")
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
                .unwrap_or_else(|| {
                    db_path
                        .parent()
                        .filter(|p| !p.as_os_str().is_empty())
                        .map(|p| p.join(".knowledge"))
                        .unwrap_or_else(|| PathBuf::from(".knowledge"))
                });
            (db_path, knowledge)
        }
        None => {
            let store = crate::store_paths::resolve_store(None);
            (store.db, store.knowledge)
        }
    }
}

/// Dashboard CLI contract test hook: the banner lines for a bound address and resolved db.
fn banner_lines(host: &str, port: u16, db: &Path, read_only: bool) -> Vec<String> {
    let url = cairn_daemon::lifecycle::format_host_port(host, port);
    let mode_line = if read_only {
        "  read-only (CAIRN_READ_ONLY); Ctrl-C to stop".to_string()
    } else {
        "  localhost-only; Ctrl-C to stop".to_string()
    };
    vec![
        format!("cairn dashboard: http://{url}  (db: {})", db.display()),
        mode_line,
    ]
}

fn missing_db_warning(db: &Path) -> Option<String> {
    (!db.exists()).then(|| {
        format!(
            "db not found at {}; views are empty, run `cairn index`.",
            crate::ui::whole(db.display())
        )
    })
}

/// Start the loopback-only web dashboard; blocks until interrupted.
pub fn run(args: DashboardArgs) -> ExitCode {
    if !is_loopback_host(&args.host) {
        // Usage errors exit 2.
        let mut cmd = clap::Command::new("cairn dashboard");
        let error = cmd.error(
            clap::error::ErrorKind::InvalidValue,
            format!(
                "refusing to bind --host {}: the dashboard is localhost-only",
                args.host
            ),
        );
        error.exit();
    }
    let (db, knowledge) = resolve_store_paths(args.db.as_deref());
    let bind: SocketAddr = SocketAddr::new(
        args.host
            .trim_matches(['[', ']'])
            .parse::<IpAddr>()
            .unwrap_or(IpAddr::from([127, 0, 0, 1])),
        args.port,
    );
    let runtime = match tokio::runtime::Runtime::new() {
        Ok(runtime) => runtime,
        Err(e) => {
            ui::error(&e.to_string());
            return ExitCode::FAILURE;
        }
    };
    let read_only = crate::display::env_flag("CAIRN_READ_ONLY");
    let serving = runtime.block_on(serve_with_banner(
        bind, &args.host, &db, &knowledge, read_only,
    ));
    match serving {
        Err(e) => {
            ui::error(&e.to_string());
            ExitCode::FAILURE
        }
        Ok(()) => {
            // Ctrl-C is the documented stop: exit 0.
            println!("dashboard stopped");
            ExitCode::SUCCESS
        }
    }
}

async fn serve_with_banner(
    bind: SocketAddr,
    display_host: &str,
    db: &Path,
    knowledge: &Path,
    read_only: bool,
) -> std::io::Result<()> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let actual_port = listener.local_addr()?.port();
    for line in banner_lines(display_host, actual_port, db, read_only) {
        println!("{line}");
    }
    if let Some(warning) = missing_db_warning(db) {
        ui::warning(&warning);
    }
    let app = crate::dashboard::router(crate::dashboard::AppState::new(
        Some(db.to_string_lossy().into_owned()),
        Some(knowledge.to_string_lossy().into_owned()),
    ));
    axum::serve(listener, app)
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
        })
        .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loopback_guard_accepts_only_localhost_binds() {
        assert!(is_loopback_host("localhost"));
        assert!(is_loopback_host("LOCALHOST"));
        assert!(is_loopback_host("127.0.0.1"));
        assert!(is_loopback_host("::1"));
        assert!(is_loopback_host("[::1]"));
        assert!(!is_loopback_host("0.0.0.0"));
        assert!(!is_loopback_host("192.168.1.10"));
        assert!(!is_loopback_host("example.com"));
    }

    #[test]
    fn a_missing_db_is_warned_about() {
        let lines = banner_lines("127.0.0.1", 8501, Path::new("/nonexistent/store.kg"), false);
        assert_eq!(
            lines[0],
            "cairn dashboard: http://127.0.0.1:8501  (db: /nonexistent/store.kg)"
        );
        assert_eq!(lines[1], "  localhost-only; Ctrl-C to stop");
        let warning = missing_db_warning(Path::new("/nonexistent/store.kg")).expect("warning");
        assert!(warning.starts_with("db not found at /nonexistent/store.kg"));
        assert_eq!(missing_db_warning(&std::env::temp_dir()), None);
        let ro_lines = banner_lines("127.0.0.1", 8501, &std::env::temp_dir(), true);
        assert!(ro_lines[1].contains("read-only"), "{}", ro_lines[1]);
    }

    #[test]
    fn explicit_db_derives_sibling_knowledge_dir() {
        let _env = crate::test_env::EnvScope::new("dashboard-db-knowledge");
        let (db, knowledge) = resolve_store_paths(Some("/tmp/other-store/custom.kg"));
        assert_eq!(db, PathBuf::from("/tmp/other-store/custom.kg"));
        assert_eq!(knowledge, PathBuf::from("/tmp/other-store/.knowledge"));
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn dashboard_serves_the_overview_over_http() {
        let dir = std::env::temp_dir().join(format!("cairn-dashboard-{}", std::process::id()));
        let db_path = dir.join("store.kg");
        let knowledge = dir.join(".knowledge");
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
            .await
            .expect("bind");
        let addr = listener.local_addr().expect("addr");
        drop(listener);
        let server = tokio::spawn(async move {
            serve_with_banner(addr, "127.0.0.1", &db_path, &knowledge, false).await
        });
        // Bounded retry until the listener is live.
        let mut body = None;
        for _ in 0..50 {
            if let Some((_, bytes)) = cairn_daemon::lifecycle::http_get(
                "127.0.0.1",
                addr.port(),
                "/",
                std::time::Duration::from_secs(2),
            ) {
                body = Some(String::from_utf8_lossy(&bytes).into_owned());
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let body = body.expect("dashboard body");
        assert!(body.contains("<h1>Cairn Dashboard</h1>"), "body {body}");
        assert!(
            body.contains("href=\"/static/app.css?v="),
            "asset version rides the css href"
        );
        server.abort();
    }

    #[test]
    fn banner_brackets_ipv6_and_omits_false_read_only_claim() {
        let lines = banner_lines("::1", 8765, Path::new("/nonexistent/store.kg"), false);
        assert_eq!(
            lines[0],
            "cairn dashboard: http://[::1]:8765  (db: /nonexistent/store.kg)"
        );
        assert!(
            !lines[1].contains("read-only"),
            "default writable settings dashboard must not claim read-only: {}",
            lines[1]
        );
        assert!(is_loopback_host("[::1]"));
    }
}
