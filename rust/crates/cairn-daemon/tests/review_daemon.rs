// F8
//! Daemon server, tool read-only gate, healthz probe, IPv6 bind, and plist permission contracts.

use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::Duration;

mod common;

use cairn_daemon::lifecycle;
use cairn_daemon::server::{self, DaemonConfig};
use common::{McpClient, http_request, seeded_store};
use serde_json::{Value, json};

fn spawn_single_response(raw_response: &'static [u8]) -> (u16, std::thread::JoinHandle<()>) {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind stub");
    let port = listener.local_addr().expect("addr").port();
    let handle = std::thread::spawn(move || {
        if let Ok((mut stream, _)) = listener.accept() {
            let mut buf = [0u8; 2048];
            let _ = stream.read(&mut buf);
            let _ = stream.write_all(raw_response);
        }
    });
    (port, handle)
}

fn count_files(root: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(root) else {
        return 0;
    };
    entries
        .flatten()
        .map(|entry| {
            let path = entry.path();
            if path.is_dir() { count_files(&path) } else { 1 }
        })
        .sum()
}

#[tokio::test(flavor = "multi_thread")]
async fn keyed_daemon_accepts_remote_host_header_on_mcp() {
    let temp = seeded_store("keyed-remote-host");
    let mut config = DaemonConfig::for_store(temp.0.join("nav-store.kg"));
    config.api_key = Some("remote-test-token".to_string());
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().expect("bind"))
        .await
        .expect("serve");

    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "remote-host-test", "version": "0"}
        }
    })
    .to_string();

    let ok = http_request(
        addr,
        "POST",
        "/mcp",
        &[
            ("Host", "192.0.2.10:9876"),
            ("Authorization", "Bearer remote-test-token"),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        Some(&init_body),
    )
    .expect("remote host mcp init");
    assert_eq!(
        ok.status(),
        200,
        "keyed daemon must admit non-loopback Host headers on /mcp: {} {}",
        ok.status_line,
        ok.body
    );

    let denied = http_request(
        addr,
        "POST",
        "/mcp",
        &[
            ("Host", "192.0.2.10:9876"),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        Some(&init_body),
    )
    .expect("unauthenticated remote host");
    assert_eq!(denied.status(), 401);

    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn keyless_daemon_admits_alternate_loopback_ip_and_refuses_foreign_host_on_mcp() {
    let temp = seeded_store("keyless-loopback-host");
    let mut config = DaemonConfig::for_store(temp.0.join("nav-store.kg"));
    config.api_key = None;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().expect("bind"))
        .await
        .expect("serve");

    let init_body = json!({
        "jsonrpc": "2.0",
        "id": 1,
        "method": "initialize",
        "params": {
            "protocolVersion": "2025-03-26",
            "capabilities": {},
            "clientInfo": {"name": "loopback-host-test", "version": "0"}
        }
    })
    .to_string();

    let alt_loopback = format!("127.0.0.2:{}", addr.port());
    let ok = http_request(
        addr,
        "POST",
        "/mcp",
        &[
            ("Host", &alt_loopback),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        Some(&init_body),
    )
    .expect("alternate loopback host");
    assert_eq!(
        ok.status(),
        200,
        "keyless daemon must admit loopback Host 127.0.0.2: {} {}",
        ok.status_line,
        ok.body
    );

    let evil = format!("evil.example:{}", addr.port());
    let forbidden = http_request(
        addr,
        "POST",
        "/mcp",
        &[
            ("Host", &evil),
            ("Content-Type", "application/json"),
            ("Accept", "application/json, text/event-stream"),
        ],
        Some(&init_body),
    )
    .expect("foreign host");
    assert_eq!(forbidden.status(), 403);

    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn read_only_keyed_daemon_refuses_bundle_writes_without_touching_disk() {
    let temp = seeded_store("readonly-bundle");
    let knowledge = temp.0.join(".knowledge");
    let mut config = DaemonConfig::for_store(temp.0.join("nav-store.kg"));
    config.knowledge_path = knowledge.clone();
    config.read_only = true;
    config.api_key = Some("ro-key".to_string());
    config.allow_writes = true;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().expect("bind"))
        .await
        .expect("serve");

    let before_files = count_files(&knowledge);
    let mut client = McpClient::keyed(addr, "ro-key").expect("connect");
    client.initialize();

    let mem_resp = client.call_tool(
        "record_memory",
        json!({
            "type": "decision",
            "title": "Read-only probe decision",
            "body": "Must not be written on a read-only server"
        }),
    );
    let mem_text = mem_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        mem_text.contains("read-only server"),
        "record_memory must refuse on read-only server: {mem_resp}"
    );

    let doc_resp = client.call_tool(
        "knowledge_add",
        json!({
            "title": "Read-only probe document",
            "body": "Must not be written on a read-only server",
            "doc_type": "business_rule"
        }),
    );
    let doc_text = doc_resp["result"]["content"][0]["text"]
        .as_str()
        .unwrap_or("");
    assert!(
        doc_text.contains("read-only server"),
        "knowledge_add must refuse on read-only server: {doc_resp}"
    );

    assert_eq!(
        count_files(&knowledge),
        before_files,
        "read-only server must not write any files into the knowledge bundle"
    );
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn healthz_probe_rejects_non_200_and_unhealthy_payloads() {
    // Non-200 JSON responses must never parse as a healthz payload.
    let (port_404, t1) = spawn_single_response(
        b"HTTP/1.1 404 Not Found\r\nContent-Length: 17\r\n\r\n{\"error\":\"nope!\"}",
    );
    assert!(
        lifecycle::healthz_json(port_404, "127.0.0.1").is_none(),
        "404 JSON must not be returned by healthz_json"
    );
    t1.join().expect("stub 404");

    let (port_500, t2) = spawn_single_response(
        b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 16\r\n\r\n{\"status\":\"err\"}",
    );
    assert!(
        lifecycle::healthz_json(port_500, "127.0.0.1").is_none(),
        "500 JSON must not be returned by healthz_json"
    );
    t2.join().expect("stub 500");

    // Non-cairn HTTP 200 responses must not pass healthz_responds.
    let (port_plain, t3) = spawn_single_response(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nOK");
    assert!(
        !lifecycle::healthz_responds(port_plain, "127.0.0.1"),
        "plain 200 text must not pass healthz_responds"
    );
    t3.join().expect("stub plain");

    let (port_other_json, t4) =
        spawn_single_response(b"HTTP/1.1 200 OK\r\nContent-Length: 15\r\n\r\n{\"status\":\"ok\"}");
    assert!(
        !lifecycle::healthz_responds(port_other_json, "127.0.0.1"),
        "non-cairn 200 JSON without store identity must not pass healthz_responds"
    );
    t4.join().expect("stub other json");

    // Storeless cairn daemon returns 200 with status="unhealthy": healthz_json returns it,
    // healthz_responds must report false.
    let temp = seeded_store("unhealthy-healthz");
    let missing_db = temp.0.join("missing.kg");
    let mut config = DaemonConfig::for_store(missing_db);
    config.api_key = None;
    let (addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().expect("bind"))
        .await
        .expect("serve");
    let payload: Value =
        lifecycle::healthz_json(addr.port(), "127.0.0.1").expect("unhealthy healthz json");
    assert_eq!(payload["status"], "unhealthy");
    assert!(
        !lifecycle::healthz_responds(addr.port(), "127.0.0.1"),
        "unhealthy daemon must not pass healthz_responds"
    );
    handle.stop();
}

#[tokio::test(flavor = "multi_thread")]
async fn ipv6_loopback_mcp_url_and_healthz_probe_work_end_to_end() {
    assert_eq!(lifecycle::mcp_url(9876, "::1"), "http://[::1]:9876/mcp");
    assert_eq!(lifecycle::mcp_url(9876, "[::1]"), "http://[::1]:9876/mcp");

    let temp = seeded_store("ipv6-probe");
    let mut config = DaemonConfig::for_store(temp.0.join("nav-store.kg"));
    config.api_key = None;
    let Ok((addr, handle)) =
        server::serve_config(config, "[::1]:0".parse().expect("ipv6 loopback")).await
    else {
        return; // IPv6 disabled on this host
    };
    assert!(
        lifecycle::healthz_responds(addr.port(), "::1"),
        "healthz_responds must reach [::1] with bracketed Host header"
    );
    assert!(
        lifecycle::healthz_responds(addr.port(), "[::1]"),
        "healthz_responds must accept bracketed [::1]"
    );
    let payload = lifecycle::healthz_json(addr.port(), "::1").expect("ipv6 healthz json");
    assert_eq!(payload["status"], "ok");
    handle.stop();
}

#[cfg(unix)]
#[test]
fn plist_file_is_written_with_owner_only_permissions() {
    use std::os::unix::fs::PermissionsExt as _;

    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let dir = std::env::temp_dir().join(format!("cairn-plist-mode-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    let path = dir.join("dev.cairn.mcp.plist");

    // Pre-create with 0o644 to verify existing permissions are tightened too.
    std::fs::write(&path, "old").expect("seed");
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).expect("chmod 644");

    let plist = lifecycle::render_plist(
        "/usr/local/bin/cairn",
        9876,
        "127.0.0.1",
        Some("/ws"),
        Some("/store/.kg"),
        Some("/store/.knowledge"),
        false,
        Some("secret-token"),
        false,
    );
    lifecycle::write_plist_file(&path, &plist).expect("write plist");
    let mode = std::fs::metadata(&path).expect("meta").permissions().mode() & 0o777;
    assert_eq!(mode, 0o600, "plist mode must be 0600, got {mode:o}");

    let _ = std::fs::remove_dir_all(&dir);
}

#[tokio::test(flavor = "multi_thread")]
async fn serve_handle_shutdown_drains_promptly_without_fixed_delay() {
    let temp = seeded_store("shutdown-drain");
    let mut config = DaemonConfig::for_store(temp.0.join("nav-store.kg"));
    config.api_key = None;
    let (_addr, handle) = server::serve_config(config, "127.0.0.1:0".parse().expect("bind"))
        .await
        .expect("serve");

    let started = std::time::Instant::now();
    assert!(
        handle.shutdown(Duration::from_secs(5)).await,
        "idle server must drain cleanly within the timeout"
    );
    assert!(
        started.elapsed() < Duration::from_secs(1),
        "idle shutdown must not sleep a fixed 5s; took {:?}",
        started.elapsed()
    );
    assert!(
        lifecycle::TERM_WAIT_TIMEOUT > Duration::from_secs(5),
        "SIGTERM wait budget must exceed the 5s daemon drain window"
    );
}

#[test]
fn resolve_daemon_api_key_falls_back_to_persisted_file() {
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .expect("clock")
        .as_nanos();
    let home =
        std::env::temp_dir().join(format!("cairn-auth-daemon-{}-{nanos}", std::process::id()));
    std::fs::create_dir_all(&home).expect("home");
    std::fs::write(home.join("mcp-api-key"), "persisted-daemon-tok\n").expect("key");
    let home_str = home.to_string_lossy().into_owned();
    let _pin = common::EnvPin::new(&[
        ("CAIRN_HOME", Some(home_str.as_str())),
        ("CAIRN_MCP_API_KEY", None),
    ]);

    assert_eq!(
        cairn_daemon::auth::resolve_daemon_api_key(Some("flag-tok")).as_deref(),
        Some("flag-tok")
    );
    assert_eq!(
        cairn_daemon::auth::resolve_daemon_api_key(None).as_deref(),
        Some("persisted-daemon-tok")
    );
    let _ = std::fs::remove_dir_all(&home);
}
