//! Query engine: FTS5 search, definition lookup, callers/callees, impact, explore, trace.

pub mod blast;
pub mod convert;
pub mod entry_links;
pub mod graph;
pub mod grep;
pub mod ingest;
pub mod review;
pub mod search;
pub mod skillgen;
pub mod tasks;
pub mod textfmt;
pub mod tools_documents;
pub mod tools_federation;
pub mod tools_flow;
pub mod tools_km;
pub mod tools_nav;
pub mod tools_repo;
pub mod tools_search;
pub mod tools_wiki;
pub mod word_search;

#[cfg(feature = "local-embed")]
pub use cairn_embed::embed_native;
pub use cairn_embed::http;
pub use cairn_util::json_compat;

/// Env-mutating embedding tests serialize here; values restore after the body.
#[cfg(test)]
pub(crate) static EMBED_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
