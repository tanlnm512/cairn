//! Build path: scanner, parallel builder, resolver, incremental graft, streaming closure.

pub mod builder;
pub mod closure;
pub mod config;
pub mod dataflow;
pub mod embeddings;
pub mod gitignore;
pub mod incremental;
pub mod parse_dispatch;
pub mod resolver;
pub mod scanner;
pub mod scip;
pub mod state;
pub mod timefmt;

pub use builder::{BuildSummary, ResolutionCounts, StageTimings, build_graph};
