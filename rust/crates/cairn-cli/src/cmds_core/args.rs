//! Core subcommand and argument definitions.

use crate::pack;
use cairn_query::tools_repo::{
    CLI_DEFAULT_CLUSTER_CAP, CLI_DEFAULT_HOTSPOT_CAP, CLI_DEFAULT_HUB_CAP,
};
use clap::Subcommand;

const DEFAULT_PATH_LIMIT: i64 = 50;

#[derive(Subcommand)]
pub enum CoreCommand {
    /// Register this workspace with cairn's central store.
    Init(InitArgs),
    /// Show resolved store paths for this workspace (or all registered ones).
    Config(ConfigArgs),
    /// Index the workspace step by step, ending with route and link counts.
    Index(IndexArgs),
    /// Preview what an index would cover and suggest excludes; creates no index.
    Census(CensusArgs),
    /// Build (or rebuild) the code graph.
    Build(BuildArgs),
    /// Import a SCIP index into an already-built graph as an edges-only overlay.
    #[command(name = "import-scip")]
    ImportScip(ImportScipArgs),
    /// Show graph statistics.
    Stats(StatsArgs),
    /// Checkpoint the graph DB's WAL into the main file (TRUNCATE).
    Checkpoint(CheckpointArgs),
    /// Incremental graph update from git diff (or a single changed file).
    Update(UpdateArgs),
    /// Find where a SYMBOL is defined.
    #[command(name = "def")]
    Def(DefArgs),
    /// Find callers of SYMBOL; precise by default, --fuzzy adds noisier name-matched sites.
    Callers(CallersArgs),
    /// Search code, documents and memories as one ranked list.
    Search(SearchArgs),
    /// Find what a SYMBOL calls.
    Callees(CalleesArgs),
    /// Recursive impact analysis: what breaks if SYMBOL changes.
    Impact(ImpactArgs),
    /// Cross-repo dependencies for REPO.
    Deps(DepsArgs),
    /// Build the semantic embedding index over the symbol graph.
    Embed(EmbedArgs),
    /// Search indexed files and group matches by enclosing symbol.
    Grep(GrepArgs),
    /// Show directory clusters, hubs, and workspace hotspots.
    Map(MapArgs),
    /// Directory/package structure of REPO with symbol counts.
    Tree(TreeArgs),
    /// Build a deterministic, token-budgeted context pack for a task.
    Pack(pack::PackArgs),
    /// Print shortest structural paths between two symbols.
    #[command(name = "path")]
    Path(PathArgs),
    /// Load relevant context (compass + memory + wiki) for a file.
    Context(ContextArgs),
    /// Map a user story to its flow: entry candidates, numbered steps, diagram, criteria gaps.
    Story(StoryArgs),
    /// Show reverse dependents for symbols touched by a git diff.
    Blast(BlastArgs),
    /// Precomputed dataflow index for public symbols.
    Dataflow {
        #[command(subcommand)]
        command: DataflowCommand,
    },
    /// Print rationale comments (NOTE/WHY/HACK), ordered by file and line.
    Rationale(RationaleArgs),
    /// Review-context pack and review-loop hooks for a change.
    Review(ReviewArgs),
    /// Generate visual diagrams from the graph.
    Viz(VizArgs),
}

#[derive(Subcommand)]
pub enum DataflowCommand {
    /// Build the dataflow index.
    Build(DataflowBuildArgs),
    /// Look up a symbol's dataflow facts.
    Lookup(DataflowLookupArgs),
}

#[derive(clap::Args)]
pub struct InitArgs {
    /// Workspace root (default: cwd).
    #[arg(long = "workspace")]
    pub ws_arg: Option<String>,
    /// Register without building the graph.
    #[arg(long = "no-build", default_value_t = false)]
    pub no_build: bool,
    /// Install cairn git hooks (post-commit, post-checkout) in discovered repos.
    #[arg(long = "with-hooks", default_value_t = false)]
    pub with_hooks: bool,
}

#[derive(clap::Args)]
#[group(multiple = false)]
pub struct ConfigArgs {
    /// List all registered workspaces.
    #[arg(long = "list")]
    pub list_all: bool,
    /// Print a path-free .mcp.json snippet for agents.
    #[arg(long = "mcp-config")]
    pub mcp_config: bool,
    /// Print only the resolved graph DB path (machine-readable; for scripting).
    #[arg(long = "db")]
    pub db_only: bool,
    /// Emit the resolved store paths as a single JSON object (machine-readable probe).
    #[arg(long = "json")]
    pub as_json: bool,
}

#[derive(clap::Args)]
pub struct IndexArgs {
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
}

#[derive(clap::Args)]
pub struct CensusArgs {
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// Write the suggested excludes to cairn.json without asking.
    #[arg(long = "yes", default_value_t = false)]
    pub yes: bool,
}

#[derive(clap::Args)]
pub struct BuildArgs {
    /// Only build this repo.
    #[arg(long = "repo")]
    pub repo: Option<String>,
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Stage the full build and swap it in; --staging adds the before-swap closure and checkpoint and refuses an empty build; cannot be combined with --repo.
    #[arg(long = "staging", default_value_t = false)]
    pub staging: bool,
    /// Materialize the transitive closure (skipped by default).
    #[arg(long = "with-closure", default_value_t = false)]
    pub with_closure: bool,
}

#[derive(clap::Args)]
pub struct ImportScipArgs {
    /// Path to the SCIP index file.
    pub scip_file: String,
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// SQLite DB path (default: central store for this workspace).
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Rebuild the transitive closure after import (skipped by default).
    #[arg(long = "with-closure", default_value_t = false)]
    pub with_closure: bool,
}

#[derive(clap::Args)]
pub struct StatsArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
}

#[derive(clap::Args)]
pub struct CheckpointArgs {
    /// SQLite DB path (default: central store for this workspace).
    #[arg(long = "db")]
    pub db: Option<String>,
}

#[derive(clap::Args)]
pub struct UpdateArgs {
    /// Specific repo to update.
    #[arg(long = "repo")]
    pub repo: Option<String>,
    /// Specific file changed (for PostToolUse hooks); excludes --diff-ref, --no-decay and --knowledge.
    #[arg(
        long = "file",
        conflicts_with_all = ["diff_ref", "no_decay", "knowledge"]
    )]
    pub file_path: Option<String>,
    /// Git ref range A..B or A...B to scope changed-file detection to.
    #[arg(long = "diff-ref")]
    pub diff_ref: Option<String>,
    /// Workspace root.
    #[arg(long = "workspace")]
    pub workspace: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Knowledge bundle path (for the post-update memory staleness scan).
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
    /// Skip the post-update memory decay pass.
    #[arg(long = "no-decay")]
    pub no_decay: bool,
}

#[derive(clap::Args)]
pub struct DefArgs {
    /// Symbol name to find.
    pub symbol: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct CallersArgs {
    /// Symbol name to look up.
    pub symbol: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Also match unresolved edges by name.
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Leave out edges pinned on name uniqueness alone.
    #[arg(long = "strict", conflicts_with = "fuzzy")]
    pub strict: bool,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct SearchArgs {
    /// Search text; `*` wildcards match code names in keyword ranking.
    pub query: String,
    /// Ranking: keyword and vectors fused, vectors only, or keyword only.
    #[arg(long = "mode", default_value = "hybrid",
          value_parser = ["hybrid", "semantic", "keyword"])]
    pub mode: String,
    /// Layers searched: code, docs (passages, knowledge documents, generated pages), memory or all.
    #[arg(long = "scope", default_value = "all",
          value_parser = ["code", "docs", "memory", "all"])]
    pub scope: String,
    /// Search the code of every registered workspace store (with --scope code).
    #[arg(long = "all-stores")]
    pub all_stores: bool,
    /// Max hits in the whole list (1-1000).
    #[arg(long = "limit", default_value_t = 20, allow_negative_numbers = true,
          value_parser = clap::value_parser!(i64).range(1..=1000))]
    pub limit: i64,
    /// Min cosine similarity of a code or docs vector match (0.0-1.0).
    #[arg(long = "threshold", default_value_t = 0.3, allow_negative_numbers = true,
          value_parser = parse_threshold)]
    pub threshold: f64,
    /// Search afresh even when an accepted path matches the query.
    #[arg(long = "no-cache")]
    pub no_cache: bool,
    /// Attach each code hit's own 1-hop callers/callees (precise-only, capped at 5 each; --scope code).
    #[arg(long = "include-callers")]
    pub include_callers: bool,
    /// Keep only code hits of this kind: class|function|method|... (--scope code).
    #[arg(long = "kind")]
    pub kind: Option<String>,
    /// Memory tier: raw|drafts|tribal|archived|pending (--scope memory).
    #[arg(long = "tier")]
    pub tier: Option<String>,
    /// Memories as of this ISO-8601 date or date-time (--scope memory).
    #[arg(long = "as-of")]
    pub as_of: Option<String>,
    /// Include superseded memory revisions (--scope memory).
    #[arg(long = "include-superseded")]
    pub include_superseded: bool,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Knowledge bundle searched for documents and memories (default: the store's `.knowledge`).
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
}

fn parse_threshold(value: &str) -> Result<f64, String> {
    value
        .parse::<f64>()
        .ok()
        .filter(|threshold| threshold.is_finite() && (0.0..=1.0).contains(threshold))
        .ok_or_else(|| "must be a finite number from 0.0 to 1.0".to_string())
}

#[derive(clap::Args)]
pub struct CalleesArgs {
    /// Symbol name to look up.
    pub symbol: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Also include unresolved outgoing calls (named-only).
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct ImpactArgs {
    /// Symbol name to analyze.
    pub symbol: String,
    /// Max traversal depth (1-100).
    #[arg(long = "depth", default_value_t = 10)]
    pub depth: i64,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
    /// Also traverse unresolved name-only edges.
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Leave out edges pinned on name uniqueness alone.
    #[arg(long = "strict", conflicts_with = "fuzzy")]
    pub strict: bool,
    /// List test symbols among the impacted (hidden by default).
    #[arg(long = "include-tests")]
    pub include_tests: bool,
    /// Flag cycle-carrying results above --threshold as name collisions and fall back to the dataflow index.
    #[arg(long = "guard")]
    pub guard: bool,
    /// Impacted-symbol count above which --guard treats a cycle-carrying result as a collision.
    #[arg(long = "threshold", default_value_t = 100, requires = "guard")]
    pub threshold: usize,
}

#[derive(clap::Args)]
pub struct DepsArgs {
    /// Repo id to map.
    pub repo: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct TreeArgs {
    /// Repo id to summarize.
    pub repo: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct PathArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Origin pattern: substring of a symbol or qualified name.
    #[arg(long = "from")]
    pub from_pattern: String,
    /// Destination pattern: substring of a symbol or qualified name.
    #[arg(long = "to")]
    pub to_pattern: String,
    /// Also traverse ambiguous and unresolved edges.
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Edge budget between endpoints (default: closure depth).
    #[arg(long = "max-depth")]
    pub max_depth: Option<i64>,
    /// Maximum printed paths.
    #[arg(long = "limit", default_value_t = DEFAULT_PATH_LIMIT)]
    pub limit: i64,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct EmbedArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Embedding batch size.
    #[arg(long = "batch-size", default_value_t = 64)]
    pub batch_size: usize,
    /// Max symbols to embed (debug).
    #[arg(long = "limit")]
    pub limit: Option<usize>,
    /// Skip deleting embedding rows for symbols that no longer exist.
    #[arg(long = "no-reap")]
    pub no_reap: bool,
    /// Download the native bge-m3 model weights and exit (local-embed builds).
    #[arg(long = "download-model")]
    pub download_model: bool,
    /// Force the ANN index rebuild when CAIRN_ANN_BACKEND disables it (otherwise every embed rebuilds it).
    #[arg(long = "build-index")]
    pub build_index: bool,
    /// Store one vector per symbol (the single-vector build).
    #[arg(long = "no-multivector", default_value_t = false)]
    pub no_multivector: bool,
}

#[derive(clap::Args)]
pub struct GrepArgs {
    /// Pattern to search for.
    pub pattern: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Ignore case.
    #[arg(long = "ignore-case", short = 'i')]
    pub ignore_case: bool,
    /// Treat PATTERN as a literal.
    #[arg(long = "fixed")]
    pub fixed: bool,
    /// Only search repository-relative paths under this prefix.
    #[arg(long = "in", default_value = "")]
    pub path_prefix: String,
    /// Maximum hits returned.
    #[arg(long = "max-hits", default_value_t = cairn_query::grep::DEFAULT_MAX_HITS, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
    pub max_hits: usize,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct MapArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
    /// Maximum directory clusters per repository.
    #[arg(long = "max-clusters", default_value_t = CLI_DEFAULT_CLUSTER_CAP, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
    pub max_clusters: usize,
    /// Maximum in-degree hubs per cluster.
    #[arg(long = "max-hubs", default_value_t = CLI_DEFAULT_HUB_CAP, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
    pub max_hubs: usize,
    /// Maximum workspace-wide hotspots.
    #[arg(long = "max-hotspots", default_value_t = CLI_DEFAULT_HOTSPOT_CAP, value_parser = clap::builder::RangedU64ValueParser::<usize>::new().range(1..))]
    pub max_hotspots: usize,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

/// The blast `--format` choices (click.Choice parity).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum BlastFormat {
    Text,
    Markdown,
    Mermaid,
    Json,
}

impl BlastFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
            Self::Mermaid => "mermaid",
            Self::Json => "json",
        }
    }
}

#[derive(clap::Args)]
pub struct BlastArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Compare against this ref's merge base.
    #[arg(long = "base")]
    pub base: Option<String>,
    /// Output format.
    #[arg(long = "format", default_value = "text")]
    pub output_format: BlastFormat,
    /// Also traverse unresolved name-only edges.
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Reindex drifted files before diffing.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
    /// Write to file instead of stdout.
    #[arg(long = "output")]
    pub output: Option<String>,
}

#[derive(clap::Args)]
pub struct StoryArgs {
    /// Story text, optionally with acceptance criteria lines; `-` reads stdin.
    pub story: Option<String>,
    /// Read the story from a file (`-` for stdin).
    #[arg(long = "file", conflicts_with = "story")]
    pub file: Option<String>,
    /// Trace this entry instead of the top candidate: a handler or symbol name, or a route label.
    #[arg(long = "entry", conflicts_with = "entry_id")]
    pub entry: Option<String>,
    /// Trace the candidate or symbol with this id.
    #[arg(long = "entry-id")]
    pub entry_id: Option<String>,
    /// Other entry candidates listed.
    #[arg(long = "candidates", default_value_t = 3,
          value_parser = clap::value_parser!(u32).range(0..=50))]
    pub candidates: u32,
    /// Deepest call hop traced.
    #[arg(long = "max-depth", default_value_t = 8,
          value_parser = clap::value_parser!(i64).range(1..=20))]
    pub max_depth: i64,
    /// Store the traced flow as confirmed: later matching stories answer from it until a
    /// symbol it names is renamed or removed.
    #[arg(long = "confirm")]
    pub confirm: bool,
    /// Search afresh even when a confirmed flow matches the story.
    #[arg(long = "no-cache")]
    pub no_cache: bool,
    /// Ignore the workspace's business terms, to compare the report without them.
    #[arg(long = "no-terms", conflicts_with_all = ["confirm", "recheck"])]
    pub no_terms: bool,
    /// Re-run confirmed flows against the current code and report drift and new gaps: the
    /// flow named by memory id, slug or title, or every confirmed flow.
    #[arg(long = "recheck", value_name = "FLOW", num_args = 0..=1, default_missing_value = "",
          conflicts_with_all = ["story", "file", "confirm", "entry", "entry_id", "no_cache"])]
    pub recheck: Option<String>,
    /// With --recheck: every confirmed flow.
    #[arg(long = "all", requires = "recheck")]
    pub all: bool,
    /// Knowledge bundle holding confirmed flows and terms (default: the store's `.knowledge`).
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit compact JSON.
    #[arg(long = "json")]
    pub as_json: bool,
}

#[derive(clap::Args)]
pub struct ContextArgs {
    /// File to load context for.
    pub file_path: String,
    /// Knowledge bundle path.
    #[arg(long = "knowledge")]
    pub knowledge: Option<String>,
    /// Reindex drifted files before answering.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

/// The review `--format` choices (click.Choice parity).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum ReviewFormat {
    Text,
    Markdown,
}

impl ReviewFormat {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Text => "text",
            Self::Markdown => "markdown",
        }
    }
}

#[derive(clap::Args)]
pub struct ReviewArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Build the review pack for the diff against this ref's merge base.
    #[arg(long = "base")]
    pub base: Option<String>,
    /// Check the diff against recorded mistake and pattern memories.
    #[arg(long = "pre-submit")]
    pub pre_submit: bool,
    /// Record a resolved review-comment event JSON as a memory (uses none of the diff flags).
    #[arg(
        long = "capture-event",
        conflicts_with_all = ["output_format", "fuzzy", "refresh", "no_refresh"]
    )]
    pub capture_event: Option<String>,
    /// With --pre-submit, exit non-zero when a mistake or pattern matches the diff.
    #[arg(long = "gate")]
    pub gate: bool,
    /// Pack rendering format.
    #[arg(long = "format", default_value = "text")]
    pub output_format: ReviewFormat,
    /// Also traverse unresolved name-only edges.
    #[arg(long = "fuzzy", default_value_t = false)]
    pub fuzzy: bool,
    /// Reindex drifted files before diffing.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Diff against the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}

#[derive(clap::Args)]
pub struct DataflowBuildArgs {
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Cap on public symbols indexed per run (default: CAIRN_DATAFLOW_MAX_SYMBOLS, else 2000).
    #[arg(long = "max-symbols", allow_negative_numbers = true)]
    pub max_symbols: Option<i64>,
}

#[derive(clap::Args)]
pub struct DataflowLookupArgs {
    /// Symbol to look up.
    pub symbol: String,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON.
    #[arg(long = "json")]
    pub as_json: bool,
}

#[derive(clap::Args)]
pub struct RationaleArgs {
    /// Symbol name or qualified-name substring (case-insensitive).
    #[arg(long = "symbol")]
    pub symbol: Option<String>,
    /// File path substring (case-insensitive).
    #[arg(long = "file")]
    pub file_pattern: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Emit JSON rows.
    #[arg(long = "json")]
    pub as_json: bool,
}

/// The viz `--format` choices (click.Choice parity).
#[derive(Clone, Copy, Debug, PartialEq, Eq, clap::ValueEnum)]
pub enum VizFormat {
    Mermaid,
    Dot,
    Json,
}

/// The viz `--scope` choices (click.Choice parity).
#[derive(Clone, Copy, Debug, clap::ValueEnum)]
pub enum VizScope {
    Symbol,
    Module,
    Impact,
    Repo,
    Deps,
}

#[derive(clap::Args)]
pub struct VizArgs {
    /// Output format.
    #[arg(long = "format", default_value = "mermaid")]
    pub format: VizFormat,
    /// Graph scope.
    #[arg(long = "scope", default_value = "symbol")]
    pub scope: VizScope,
    /// Symbol name (scope=symbol/impact).
    #[arg(long = "symbol")]
    pub symbol: Option<String>,
    /// Module path (scope=module).
    #[arg(long = "module")]
    pub module: Option<String>,
    /// Repo name (scope=repo).
    #[arg(long = "repo")]
    pub repo: Option<String>,
    /// Traversal depth (scope=impact, 1-100).
    #[arg(long = "depth", default_value_t = 3)]
    pub depth: i64,
    /// Write to file instead of stdout.
    #[arg(long = "output")]
    pub output: Option<String>,
    /// Wrap in OKF markdown block (Mermaid only, not with --export).
    #[arg(long = "embed")]
    pub do_embed: bool,
    /// Write one self-contained HTML file (overrides --format; not valid with --output or --embed).
    #[arg(long = "export")]
    pub export_path: Option<String>,
    /// SQLite DB path.
    #[arg(long = "db")]
    pub db: Option<String>,
    /// Reindex drifted files before reading.
    #[arg(long = "refresh", conflicts_with = "no_refresh")]
    pub refresh: bool,
    /// Answer from the current graph without reindexing.
    #[arg(long = "no-refresh")]
    pub no_refresh: bool,
}
