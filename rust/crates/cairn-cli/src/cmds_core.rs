//! Core commands: init/build/update/import-scip/stats/checkpoint/config plus
//! the graph-read surface (def/callers/callees/impact/deps/tree/path)
//! and the unified `search`.

#[macro_use]
mod shared;
mod args;
mod ask_context_review;
mod build_update;
mod census;
mod dispatch;
mod graph_read;
mod grep_map_rationale_blast;
mod index;
mod init_config;
mod search;
mod semantic_embed;
mod story;
#[cfg(test)]
mod tests;
mod viz;

pub use args::{
    BlastArgs, BlastFormat, BuildArgs, CalleesArgs, CallersArgs, CheckpointArgs, ConfigArgs,
    ContextArgs, CoreCommand, DefArgs, DepsArgs, EmbedArgs, GrepArgs, ImpactArgs, ImportScipArgs,
    InitArgs, MapArgs, PathArgs, RationaleArgs, SearchArgs, StatsArgs, StoryArgs, TreeArgs,
    UpdateArgs, VizArgs, VizFormat, VizScope,
};
pub(crate) use build_update::human_bytes;
pub use dispatch::run;
pub use init_config::{WorkspaceConfig, load_config};
pub(crate) use shared::{add_cli_resp_chars, shorten};
pub use shared::{command_error, fmt_int, usage_error};
