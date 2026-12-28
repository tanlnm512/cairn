//! Build path: scanner, parallel builder, resolver, incremental graft, streaming closure.

pub mod builder;
pub mod census;
pub mod closure;
pub mod config;
pub mod dataflow;
pub mod embed_pass;
pub mod embeddings;
pub mod gitignore;
pub mod incremental;
pub mod links;
pub mod parse_dispatch;
pub mod resolver;
pub mod scanner;
pub mod scip;
pub mod state;
pub mod timefmt;
pub mod type_index;

pub use builder::{BuildSummary, ResolutionCounts, StageTimings, build_graph};
