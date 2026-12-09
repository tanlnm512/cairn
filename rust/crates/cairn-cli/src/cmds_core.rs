//! Core commands: init/build/update/import-scip/stats/checkpoint/config plus
//! the graph-read surface (def/callers/callees/search/impact/deps/tree/path/
//! taint/federated-search/pack).

#[macro_use]
mod shared;
mod args;
mod ask_context_review;
mod build_update;
mod dataflow_communities_viz;
mod dispatch;
mod graph_read;
mod grep_map_rationale_blast;
mod init_config;
mod semantic_embed;
mod story;
#[cfg(test)]
mod tests;

pub use args::{
    AskArgs, BlastArgs, BlastFormat, BuildArgs, CalleesArgs, CallersArgs, CheckpointArgs,
    CommunitiesArgs, ConfigArgs, ContextArgs, CoreCommand, DataflowBuildArgs, DataflowCommand,
    DataflowLookupArgs, DefArgs, DepsArgs, EmbedArgs, FederatedSearchArgs, GrepArgs, ImpactArgs,
    ImportScipArgs, InitArgs, MapArgs, PathArgs, RationaleArgs, ReviewArgs, ReviewFormat,
    SearchArgs, SemanticArgs, StatsArgs, StoryArgs, TaintArgs, TreeArgs, UpdateArgs, VizArgs,
    VizFormat, VizScope,
};
pub(crate) use build_update::human_bytes;
pub use dispatch::run;
pub use init_config::{WorkspaceConfig, load_config};
pub(crate) use shared::{add_cli_resp_chars, shorten};
pub use shared::{command_error, default_db_path, fmt_int, usage_error};
