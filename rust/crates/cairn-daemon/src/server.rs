//! Streamable-HTTP MCP server: the cairn tool surface, bearer + host gates, healthz.

use std::io;
use std::net::{IpAddr, SocketAddr};
use std::path::PathBuf;
use std::sync::Arc;

use axum::extract::{Request, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::middleware::Next;
use axum::response::Response;
use rmcp::model::{
    CallToolRequestParams, CallToolResponse, CallToolResult, ContentBlock, ListToolsResult,
    PaginatedRequestParams, ServerCapabilities, ServerConfig,
};
use rmcp::service::RequestContext;
use rmcp::transport::streamable_http_server::{
    StreamableHttpServerConfig, StreamableHttpService, session::local::LocalSessionManager,
};
use rmcp::{ErrorData, RoleServer, ServerHandler};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::{auth, healthz, tools};

pub const HEALTHZ_PATH: &str = "/healthz";
pub const MCP_PATH: &str = "/mcp";

/// Store wiring + policy for one daemon instance.
#[derive(Clone)]
pub struct DaemonConfig {
    pub db_path: PathBuf,
    pub workspace: PathBuf,
    pub knowledge_path: PathBuf,
    pub read_only: bool,
    /// Pre-resolved bearer key (explicit > env); None serves keyless loopback.
    pub api_key: Option<String>,
    /// Explicit opt-in for write tools on a keyless daemon.
    pub allow_writes: bool,
    /// Omit `outputSchema` and `structuredContent` duplication for token-saving wire mode.
    pub compact: bool,
    /// Runs after `record_memory` confirms a flow; its lines extend the reply.
    pub flow_confirmed: Option<tools::FlowConfirmedHook>,
}

impl DaemonConfig {
    /// Default wiring for a store path: workspace is cwd, knowledge beside the db.
    pub fn for_store(db_path: PathBuf) -> Self {
        let knowledge = db_path
            .parent()
            .map(|p| p.join(".knowledge"))
            .unwrap_or_else(|| PathBuf::from(".knowledge"));
        let workspace = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        Self {
            db_path,
            workspace,
            knowledge_path: knowledge,
            read_only: false,
            api_key: auth::resolve_api_key(None),
            allow_writes: false,
            compact: false,
            flow_confirmed: None,
        }
    }
}

const ROUTING_INSTRUCTIONS: &str = "\
Tool routing:
- exact name: find_definition; partial or wildcard name (mode keyword): search
- meaning across code, docs and memories: search
- how X works: explore
- a business word the code names differently (known terms are read as code words): search, explore
- before an edit: search, file_api
- callers, callees, blast radius: get_callers, get_callees, impact_analysis, cross_repo_deps
- past decisions (scope memory): search
- docs, specs, wiki, compass, imported documents (scope docs): search; open a docs hit: wiki_read
- call flow: trace_flow
- does the code match a story or requirement (story argument): trace_flow
- the user accepted a story flow or an answer (type=flow or type=path; matching queries reuse it): record_memory";

/// The MCP server: every registered cairn-query tool over one store.
#[derive(Clone)]
pub struct CairnServer {
    ctx: tools::ToolCtx,
    compact: bool,
}

impl ServerHandler for CairnServer {
    fn get_info(&self) -> ServerConfig {
        let mut info = ServerConfig::new(ServerCapabilities::builder().enable_tools().build());
        info.server_info.name = "cairn".to_string();
        info.server_info.version = env!("CARGO_PKG_VERSION").to_string();
        info.instructions = Some(ROUTING_INSTRUCTIONS.to_string());
        info
    }

    // non_exhaustive result: Default + field mutation is the only construction path.
    #[allow(clippy::field_reassign_with_default)]
    async fn list_tools(
        &self,
        _request: Option<PaginatedRequestParams>,
        _context: RequestContext<RoleServer>,
    ) -> Result<ListToolsResult, ErrorData> {
        let mut result = ListToolsResult::default();
        result.tools = tools::catalog_with_options(!self.compact);
        Ok(result)
    }

    async fn call_tool(
        &self,
        request: CallToolRequestParams,
        _context: RequestContext<RoleServer>,
    ) -> Result<CallToolResponse, ErrorData> {
        let name = request.name.to_string();
        let tool_name = name.clone();
        let args = request
            .arguments
            .map(Value::Object)
            .unwrap_or_else(|| json!({}));
        let vector_search =
            tool_name == "search" && args.get("mode").and_then(Value::as_str) != Some("keyword");
        let req_chars = args.to_string().chars().count();
        let args_summary: String = {
            let raw = args.to_string();
            raw.chars().take(200).collect()
        };
        let ctx = self.ctx.clone();
        let started = std::time::Instant::now();
        let outcome = tokio::task::spawn_blocking(move || tools::dispatch(&ctx, &name, &args))
            .await
            .map_err(|e| ErrorData::internal_error(format!("tool task failed: {e}"), None))?;
        let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
        let text = match outcome {
            Ok(text) => {
                let empty_result = is_empty_tool_result(&tool_name, &text);
                let (text, truncated) = truncate_result(&tool_name, text);
                let resp_chars = text.chars().count();
                let ctx = self.ctx.clone();
                let tool = tool_name.clone();
                let summary = args_summary.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    ctx.record_tool_metrics(tools::ToolCallMetrics {
                        tool: &tool,
                        duration_ms,
                        status: "ok",
                        error: None,
                        req_chars,
                        resp_chars,
                        args_summary: &summary,
                        truncated,
                        empty_result,
                        vector_search,
                    })
                })
                .await;
                text
            }
            Err(failure) => {
                let ctx = self.ctx.clone();
                let tool = tool_name.clone();
                let summary = args_summary.clone();
                let error = failure.0.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    ctx.record_tool_metrics(tools::ToolCallMetrics {
                        tool: &tool,
                        duration_ms,
                        status: "error",
                        error: Some(&error),
                        req_chars,
                        resp_chars: 0,
                        args_summary: &summary,
                        truncated: None,
                        empty_result: false,
                        vector_search: false,
                    })
                })
                .await;
                let mut result = CallToolResult::error(vec![ContentBlock::text(failure.0.clone())]);
                if !self.compact {
                    result.structured_content = Some(json!({ "result": failure.0 }));
                }
                return Ok(result.into());
            }
        };
        let mut result = CallToolResult::success(vec![ContentBlock::text(text.clone())]);
        if !self.compact {
            result.structured_content = Some(json!({ "result": text }));
        }
        Ok(result.into())
    }
}

/// Hard cap on one tool result: cut at the last newline under the cap with a
/// fixed notice. Returns the (possibly truncated) text and `(from_chars, to_chars)` when cut.
fn truncate_result(name: &str, result: String) -> (String, Option<(usize, usize)>) {
    truncate_result_at(name, result, result_char_cap())
}

fn is_empty_tool_result(_tool: &str, text: &str) -> bool {
    const EMPTY_PREFIXES: &[&str] = &[
        "No symbols matching ",
        "No definition found ",
        "No callers found ",
        "No callees found ",
        "No memories matching ",
        "No matches for ",
        "No knowledge documents matching ",
        "No outgoing calls traced ",
        "No matches across ",
        "No indexed symbols in ",
        "No compass file found ",
        "No workflow found matching ",
        "0 results matching ",
        "0 symbols matching ",
        "No results for ",
    ];
    EMPTY_PREFIXES.iter().any(|prefix| text.starts_with(prefix))
}

/// CAIRN_MAX_RESULT_CHARS override of the 60k-per-result cap.
fn result_char_cap() -> usize {
    std::env::var("CAIRN_MAX_RESULT_CHARS")
        .ok()
        .and_then(|raw| raw.trim().parse().ok())
        .unwrap_or(60_000)
}

fn truncate_result_at(name: &str, result: String, cap: usize) -> (String, Option<(usize, usize)>) {
    let char_count = result.chars().count();
    if char_count <= cap {
        return (result, None);
    }
    let mut head: String = result.chars().take(cap).collect();
    if let Some(cut) = head.rfind('\n')
        && cut > 0
    {
        head.truncate(cut);
    }
    let text = format!(
        "{head}\n\n[TRUNCATED: '{name}' returned {char_count} chars, over the \
         {cap}-char cap. Narrow the query -- e.g. pass a smaller `limit`, use \
         fuzzy=False, a more specific pattern, or a lower `depth` -- rather \
         than relying on this truncated output.]"
    );
    let to_chars = text.chars().count();
    (text, Some((char_count, to_chars)))
}

fn unauthorized() -> Response {
    let mut response = Response::new(axum::body::Body::from("{\"error\":\"unauthorized\"}"));
    *response.status_mut() = StatusCode::UNAUTHORIZED;
    let headers = response.headers_mut();
    headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    headers.insert(header::WWW_AUTHENTICATE, HeaderValue::from_static("Bearer"));
    response
}

/// Bearer gate: 401 on bad credentials; /healthz passes through (the middleware contract).
async fn bearer_gate(State(expected): State<String>, req: Request, next: Next) -> Response {
    if req.uri().path() == HEALTHZ_PATH {
        return next.run(req).await;
    }
    let provided = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok());
    if auth::bearer_key_ok(provided, &expected) {
        next.run(req).await
    } else {
        unauthorized()
    }
}

fn forbidden() -> Response {
    let mut response = Response::new(axum::body::Body::from("{\"error\":\"forbidden host\"}"));
    *response.status_mut() = StatusCode::FORBIDDEN;
    response.headers_mut().insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json"),
    );
    response
}

/// Host gate: 403 when the Host header does not name this daemon (DNS rebinding).
async fn host_gate(State(bound): State<SocketAddr>, req: Request, next: Next) -> Response {
    let host = req
        .headers()
        .get(header::HOST)
        .and_then(|value| value.to_str().ok());
    if host_allowed(host, bound) {
        next.run(req).await
    } else {
        forbidden()
    }
}

/// True when the Host header value is `localhost` or a loopback IP literal on the bound port.
fn host_allowed(header: Option<&str>, bound: SocketAddr) -> bool {
    let Some(header) = header else {
        return false;
    };
    let Some((name, port)) = split_host(header) else {
        return false;
    };
    port == bound.port()
        && (name.eq_ignore_ascii_case("localhost")
            || name.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
}

/// Split a Host header value into `(name, port)`; IPv6 arrives bracketed, and a
/// name that still carries a colon is None.
fn split_host(header: &str) -> Option<(&str, u16)> {
    if let Some(bracketed) = header.strip_prefix('[') {
        let (name, rest) = bracketed.split_once(']')?;
        let port = rest.strip_prefix(':')?.parse().ok()?;
        Some((name, port))
    } else {
        let (name, port) = header.rsplit_once(':')?;
        if name.contains(':') {
            return None;
        }
        Some((name, port.parse().ok()?))
    }
}

/// Handle stopping a running server.
#[derive(Debug)]
pub struct ServeHandle {
    cancellation_token: CancellationToken,
    stopped: tokio::sync::watch::Receiver<bool>,
}

impl ServeHandle {
    /// Request graceful shutdown without waiting for active requests to drain.
    pub fn stop(&self) {
        self.cancellation_token.cancel();
    }

    /// Request graceful shutdown and wait up to `timeout` for the server task to exit.
    pub async fn shutdown(&self, timeout: std::time::Duration) -> bool {
        self.stop();
        let mut rx = self.stopped.clone();
        if *rx.borrow() {
            return true;
        }
        tokio::time::timeout(timeout, rx.wait_for(|done| *done))
            .await
            .is_ok_and(|res| res.is_ok())
    }
}

/// Serve on `bind`; loopback binds may run keyless, non-loopback binds require a key.
pub async fn serve_config(
    config: DaemonConfig,
    bind: SocketAddr,
) -> io::Result<(SocketAddr, ServeHandle)> {
    if config.api_key.is_none() && !bind.ip().is_loopback() {
        return Err(io::Error::other(format!(
            "cairn: refusing to serve HTTP on non-loopback host '{bind}' without an \
             API key. Set CAIRN_MCP_API_KEY or pass --api-key."
        )));
    }
    let mut http_config = StreamableHttpServerConfig::default().disable_allowed_hosts();
    http_config.json_response = true;
    let cancellation_token = http_config.cancellation_token.clone();
    let ctx = tools::ToolCtx::new(
        &config.db_path,
        &config.workspace,
        &config.knowledge_path,
        config.read_only,
    )
    .with_write_gate(config.api_key.is_some(), config.allow_writes)
    .with_flow_confirmed(config.flow_confirmed);
    let healthz_state = Arc::new(
        healthz::HealthzState::new(config.db_path.to_string_lossy(), config.read_only)
            .with_api_key(config.api_key.clone()),
    );
    let compact = config.compact;
    let session_seq = Arc::new(std::sync::atomic::AtomicU64::new(0));
    let service: StreamableHttpService<CairnServer, LocalSessionManager> =
        StreamableHttpService::new(
            move || {
                let seq = session_seq.fetch_add(1, std::sync::atomic::Ordering::Relaxed) + 1;
                Ok(CairnServer {
                    ctx: ctx.with_session_seq(seq),
                    compact,
                })
            },
            Arc::new(LocalSessionManager::default()),
            http_config,
        );
    let router = axum::Router::new()
        .route(HEALTHZ_PATH, axum::routing::get(healthz::respond))
        .with_state(healthz_state)
        .nest_service(MCP_PATH, service);
    let router = match config.api_key.clone() {
        Some(key) => router.layer(axum::middleware::from_fn_with_state(key, bearer_gate)),
        None => router,
    };
    serve_on(bind, router, cancellation_token, config.api_key.is_none()).await
}

async fn serve_on(
    bind: SocketAddr,
    router: axum::Router,
    cancellation_token: CancellationToken,
    keyless: bool,
) -> io::Result<(SocketAddr, ServeHandle)> {
    let listener = tokio::net::TcpListener::bind(bind).await?;
    let addr = listener.local_addr()?;
    let router = if keyless {
        router.layer(axum::middleware::from_fn_with_state(addr, host_gate))
    } else {
        router
    };
    let (stopped_tx, stopped_rx) = tokio::sync::watch::channel(false);
    let shutdown = cancellation_token.clone();
    tokio::spawn(async move {
        let _ = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<SocketAddr>(),
        )
        .with_graceful_shutdown(async move { shutdown.cancelled_owned().await })
        .await;
        let _ = stopped_tx.send(true);
    });
    let handle = ServeHandle {
        cancellation_token,
        stopped: stopped_rx,
    };
    Ok((addr, handle))
}

/// Serve the spike on 127.0.0.1 at an OS-assigned port; returns the bound address.
pub async fn serve(store_path: PathBuf) -> io::Result<(SocketAddr, ServeHandle)> {
    serve_config(
        DaemonConfig::for_store(store_path),
        "127.0.0.1:0".parse().expect("bind addr"),
    )
    .await
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn routing_instructions_only_name_cataloged_tools() {
        let server = CairnServer {
            ctx: tools::ToolCtx::new(
                std::path::Path::new("unused.kg"),
                std::path::Path::new("."),
                std::path::Path::new(".knowledge"),
                true,
            ),
            compact: false,
        };
        let text = server.get_info().instructions.expect("instructions set");
        let names: std::collections::HashSet<String> = tools::catalog()
            .iter()
            .map(|t| t.name.to_string())
            .collect();
        let mentioned: Vec<&str> = text
            .lines()
            .filter_map(|line| line.strip_prefix("- ")?.split_once(": "))
            .flat_map(|(_, tools)| tools.split([',', ';']))
            .flat_map(|part| part.rsplit(": ").next())
            .map(str::trim)
            .collect();
        assert!(mentioned.len() >= 8, "routing table lists tools");
        for name in mentioned {
            assert!(names.contains(name), "{name} is not a cataloged tool");
        }
    }

    #[test]
    fn truncate_result_passthrough_under_the_cap() {
        let body = "a".repeat(10);
        let (text, cut) = truncate_result_at("t", body.clone(), 10);
        assert_eq!(text, body);
        assert_eq!(cut, None);
    }

    #[test]
    fn truncate_result_cuts_at_the_last_newline_and_reports_sizes() {
        let body = format!("{}\nfinal-line", "line\n".repeat(10));
        let body_chars = body.chars().count();
        let (text, cut) = truncate_result_at("get_callers", body, 20);
        let (from, to) = cut.expect("over-cap body reports sizes");
        assert!(text.contains("line\n"));
        assert!(text.contains("[TRUNCATED: 'get_callers'"));
        assert!(
            !text.contains("final-line"),
            "tail beyond the cap is dropped"
        );
        assert_eq!(to, text.chars().count());
        assert_eq!(from, body_chars);
    }

    #[test]
    fn truncate_result_without_a_newline_keeps_the_cap_prefix() {
        let body = "x".repeat(50);
        let (text, cut) = truncate_result_at("t", body, 10);
        let (_, to) = cut.expect("sizes reported");
        assert!(text.starts_with(&"x".repeat(10)));
        assert!(text.contains("\n\n[TRUNCATED:"));
        assert_eq!(to, text.chars().count());
    }

    #[test]
    fn host_allowlist_matrix() {
        let bound: SocketAddr = "127.0.0.1:9876".parse().expect("bound addr");
        for host in [
            "127.0.0.1:9876",
            "127.255.0.9:9876",
            "localhost:9876",
            "LOCALHOST:9876",
            "[::1]:9876",
        ] {
            assert!(host_allowed(Some(host), bound), "{host} must be allowed");
        }
        for host in [
            None,
            Some("evil.example:9876"),
            Some("127.0.0.1"),
            Some("127.0.0.1:1"),
            Some("localhost:"),
            Some("0.0.0.0:9876"),
            Some("[fe80::1]:9876"),
            Some("[::1]"),
            Some("::1:9876"),
            Some("127.0.0.1:9876:1"),
            Some(""),
        ] {
            assert!(
                !host_allowed(host, bound),
                "{host:?} must be refused on {bound}"
            );
        }
    }
}
