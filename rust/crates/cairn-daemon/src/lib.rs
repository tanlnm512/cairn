//! Daemon layer: streamable-HTTP MCP server, bearer auth, healthz, reuse lifecycle.

pub mod auth;
pub mod conn_pool;
pub mod healthz;
pub mod lifecycle;
pub mod server;
pub mod tools;
