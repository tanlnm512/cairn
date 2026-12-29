//! Knowledge-layer subcommand and argument definitions.

use clap::{Args, Subcommand};

/// A unit-interval flag (`--confidence`): a finite value in 0..=1.
fn parse_unit_interval(text: &str) -> Result<f64, String> {
    let value: f64 = text
        .parse()
        .map_err(|_| "expected a number in 0..=1".to_string())?;
    (value.is_finite() && (0.0..=1.0).contains(&value))
        .then_some(value)
        .ok_or_else(|| "expected a finite value in 0..=1".to_string())
}

#[derive(Subcommand)]
pub enum KnowledgeCommand {
    /// Business knowledge document ingestion and search.
    Knowledge {
        #[command(subcommand)]
        command: KnowledgeGroup,
    },
    /// Agent memory: decisions, patterns, mistakes, workarounds.
    Memory {
        #[command(subcommand)]
        command: MemoryGroup,
    },
    /// Architectural wiki.
    Wiki {
        #[command(subcommand)]
        command: WikiGroup,
    },
    /// Compass module navigation files.
    Compass {
        #[command(subcommand)]
        command: CompassGroup,
    },
    /// Generated codebase skills.
    Skill {
        #[command(subcommand)]
        command: SkillGroup,
    },
    /// LLM task queue: any agent with the skill processes queued work.
    Task {
        #[command(subcommand)]
        command: TaskGroup,
    },
    /// Business terms: words people say, read as the words the code uses in stories.
    Term {
        #[command(subcommand)]
        command: TermGroup,
    },
    /// Check OKF conformance of the .knowledge/ bundle.
    Validate {
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Check all concepts for stale file/symbol references.
    #[command(name = "validate-paths")]
    ValidatePaths {
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
        /// Mark stale concepts (set stale=true in extensions).
        #[arg(long)]
        mark: bool,
    },
    /// Run the deterministic critic on one knowledge document.
    Verify {
        /// Concept id relative to .knowledge/ without the .md suffix.
        doc_path: String,
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum KnowledgeGroup {
    /// Store a document as knowledge.
    Add {
        /// Read body from file.
        #[arg(long = "file")]
        file: Option<String>,
        /// Inline body text.
        #[arg(long)]
        body: Option<String>,
        /// Document title.
        #[arg(long)]
        title: String,
        /// business-rule|spec|decision
        #[arg(long = "type", default_value = "spec")]
        doc_type: String,
        /// Comma-separated tags.
        #[arg(long, default_value = "")]
        tags: String,
        /// Comma-separated repos (graph bridge).
        #[arg(long, default_value = "")]
        affects: String,
        /// Comma-separated module paths.
        #[arg(long = "affects-modules", default_value = "")]
        affects_modules: String,
        /// Jira epic link.
        #[arg(long, default_value = "")]
        epic: String,
        /// Canonical URI (Jira/Confluence).
        #[arg(long, default_value = "")]
        resource: String,
        /// One-line summary (defaults to title).
        #[arg(long)]
        description: Option<String>,
    },
    /// Import documents: markdown, PDF and DOCX.
    Import(ImportArgs),
    /// Ingest sources into the knowledge bundle.
    Ingest {
        /// Fed markdown file (repeatable).
        #[arg(long = "file", value_name = "FILE")]
        files: Vec<String>,
        /// Fed markdown directory (repeatable).
        #[arg(long = "dir", value_name = "DIRECTORY")]
        dirs: Vec<String>,
        /// Repository root to scan for docs (repeatable).
        #[arg(long = "repo", value_name = "PATH")]
        repos: Vec<String>,
        /// Approve: write staged manifest rows into the store, then embed.
        #[arg(long = "ingest")]
        do_ingest: bool,
        /// Ingest drafts tagged 'draft' instead of skipping.
        #[arg(long = "include-drafts")]
        include_drafts: bool,
        /// Staging directory (default: <workspace>/.cairn/ingest-outbox).
        #[arg(long)]
        outbox: Option<String>,
    },
    /// Rebuild the knowledge index tables.
    Rebuild {
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// List isolated doc components and their doc-link tasks.
    Islands {
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
        /// Graph DB path (default: the resolved store).
        #[arg(long = "db")]
        db: Option<String>,
    },
    /// List what an entry is linked to: entries and code.
    Related {
        /// Entry id.
        #[arg(value_name = "ENTRY")]
        doc_id: String,
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
        #[arg(long = "db")]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// List likely unlinked entries for an agent, or store its suggestions.
    Suggest {
        /// Most pairs to list.
        #[arg(long, default_value_t = 20, value_parser = clap::value_parser!(i64).range(1..=20))]
        limit: i64,
        /// Store the suggestions of this file; `-` reads standard input.
        #[arg(long, value_name = "FILE", conflicts_with_all = ["limit", "as_json"])]
        from: Option<String>,
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// List suggested links, or accept and drop them.
    Review {
        /// Suggestion ids to accept (comma-separated or repeated).
        #[arg(long, value_delimiter = ',')]
        accept: Vec<String>,
        /// Suggestion ids to drop (comma-separated or repeated).
        #[arg(long, value_delimiter = ',')]
        drop: Vec<String>,
        /// Emit JSON.
        #[arg(long = "json", conflicts_with_all = ["accept", "drop"])]
        as_json: bool,
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Print the doc's upstream/downstream chain.
    Chain {
        /// Knowledge document id.
        doc_id: String,
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
        #[arg(long = "db")]
        db: Option<String>,
    },
    /// List knowledge documents.
    List {
        /// Filter by doc type.
        #[arg(long = "type")]
        doc_type: Option<String>,
        /// Filter by doc status.
        #[arg(long)]
        status: Option<String>,
        /// Filter by tag.
        #[arg(long)]
        tag: Option<String>,
        /// Emit JSON rows (concept_id, title, doc_type, doc_status).
        #[arg(long = "json")]
        as_json: bool,
    },
    /// Embed knowledge docs into the per-model vector tables.
    Embed {
        #[arg(long)]
        db: Option<String>,
        #[arg(long = "batch-size", default_value_t = 64)]
        batch_size: i64,
    },
    /// Rank docs by graph impact for a query.
    Impact {
        /// Query text.
        query: String,
        #[arg(long)]
        db: Option<String>,
        /// Max results.
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(i64).range(1..))]
        limit: i64,
    },
    /// Remove a knowledge document.
    Remove {
        /// Knowledge document id.
        doc_id: String,
        #[arg(long)]
        db: Option<String>,
    },
    /// Update a document's lifecycle status.
    Status {
        /// Knowledge document id.
        doc_id: String,
        /// active|superseded|archived
        new_status: String,
    },
    /// Export the knowledge bundle as a directory copy or tarball.
    Export {
        /// Destination directory (receives .knowledge/) or .tar.gz/.tgz/.tar path.
        #[arg(long)]
        out: String,
    },
    /// Workflow documents: ordered, editable procedural knowledge.
    Workflow {
        #[command(subcommand)]
        command: WorkflowGroup,
    },
}

// `--type`, `--tags` and `--affects` have no clap default: giving one selects the typed import.
#[derive(Args)]
pub struct ImportArgs {
    /// A file or folder; with --type, --tags or --affects a folder of markdown files.
    #[arg(value_name = "PATH")]
    pub path: Option<String>,
    /// Store as knowledge of this type [default: spec].
    #[arg(long = "type")]
    pub doc_type: Option<String>,
    /// Store as knowledge with these tags [default: ""].
    #[arg(long)]
    pub tags: Option<String>,
    /// Store as knowledge for these repos [default: ""].
    #[arg(long)]
    pub affects: Option<String>,
    /// Show what would be imported and write nothing.
    #[arg(long = "dry-run")]
    pub dry_run: bool,
    /// Store pages as written, without redaction.
    #[arg(long = "no-redact")]
    pub no_redact: bool,
    /// Stage --file, --dir and --repo sources for review.
    #[arg(long)]
    pub staged: bool,
    /// Staged: markdown file (repeatable).
    #[arg(long = "file", value_name = "FILE")]
    pub files: Vec<String>,
    /// Staged: markdown directory (repeatable).
    #[arg(long = "dir", value_name = "DIRECTORY")]
    pub dirs: Vec<String>,
    /// Staged: repository to scan (repeatable).
    #[arg(long = "repo", value_name = "PATH")]
    pub repos: Vec<String>,
    /// Staged: write the accepted documents.
    #[arg(long = "ingest")]
    pub do_ingest: bool,
    /// Staged: keep drafts, tagged 'draft'.
    #[arg(long = "include-drafts")]
    pub include_drafts: bool,
    /// Staged: staging directory.
    #[arg(long)]
    pub outbox: Option<String>,
    /// Store database path (default: the workspace's store).
    #[arg(long)]
    pub db: Option<String>,
    /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
    #[arg(long)]
    pub knowledge: Option<String>,
}

#[derive(Subcommand)]
pub enum WorkflowGroup {
    /// Add a workflow document.
    Add {
        /// Workflow title.
        #[arg(long)]
        title: String,
        /// Repeatable. Format: 'name::description[::symbol[::file]]'; at most four fields, each trimmed.
        #[arg(long = "step")]
        steps_raw: Vec<String>,
        /// Path to a YAML/JSON file containing a list of step dicts (keys: name, description, symbol, file).
        #[arg(long = "steps-file")]
        steps_file: Option<String>,
        /// Comma-separated tags.
        #[arg(long, default_value = "")]
        tags: String,
        /// Comma-separated repos (graph bridge).
        #[arg(long, default_value = "")]
        affects: String,
        /// Comma-separated module paths.
        #[arg(long = "affects-modules", default_value = "")]
        affects_modules: String,
        /// Entry symbol for `workflow sync`: a name, qualified name, or `name#file` coverage key.
        #[arg(long, default_value = "")]
        resource: String,
    },
    /// Trace a workflow's ordered steps into the code graph.
    Trace {
        /// Title, slug, or concept id.
        reference: String,
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
    },
    /// Re-trace each workflow from its entry symbol and replace its steps and body.
    Sync {
        /// Workflow ref (or --all).
        reference: Option<String>,
        /// Sync all workflows.
        #[arg(long)]
        all: bool,
        /// Preview each sync (step delta, or why it cannot re-trace); write nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Cap workflow steps.
        #[arg(long = "max-steps", default_value_t = 20,
              value_parser = clap::value_parser!(i64).range(1..))]
        max_steps: i64,
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle override.
        #[arg(long)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum TermGroup {
    /// Add a confirmed term. Agents: only after the user agreed to it.
    Add {
        /// The business word or phrase.
        name: String,
        /// The word or identifier the code uses for it.
        #[arg(long)]
        code: String,
        /// Another word people use for it (repeatable).
        #[arg(long = "alias")]
        aliases: Vec<String>,
        /// What it means, in a sentence.
        #[arg(long)]
        meaning: Option<String>,
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// List the workspace's terms.
    List {
        /// Emit JSON.
        #[arg(long = "json")]
        as_json: bool,
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Remove a term.
    Remove {
        /// The term's name.
        name: String,
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum MemoryGroup {
    /// Capture a learning.
    Record {
        /// decision|pattern|mistake|workaround
        mtype: String,
        /// Memory title.
        title: String,
        /// Memory body text.
        #[arg(long, default_value = "")]
        body: String,
        /// Related file path.
        #[arg(long)]
        resource: Option<String>,
        /// Agent confidence, a finite 0.0-1.0 value.
        #[arg(long, default_value_t = 0.7, value_parser = parse_unit_interval)]
        confidence: f64,
        /// Failure signature gate: capture only from the second occurrence.
        #[arg(long = "recurrence-key")]
        recurrence_key: Option<String>,
        /// Record-time prior stance.
        #[arg(long)]
        stance: Option<String>,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Recompute each memory's reference baseline and stance.
    Reflect {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Evolve drafts into tribal memories.
    Evolve {
        /// Memory path.
        memory_path: String,
        #[arg(long)]
        title: Option<String>,
        #[arg(long)]
        body: Option<String>,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Per-symbol history of memories.
    Timeline {
        /// Symbol cited by the memories.
        symbol: String,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Capture from a review or session event file.
    Capture {
        /// JSON transcript of the session.
        #[arg(long = "session-transcript")]
        session_transcript: Option<String>,
        /// Read the JSON transcript from stdin.
        #[arg(long = "session-transcript-stdin")]
        session_transcript_stdin: bool,
        /// Origin session id.
        #[arg(long = "session-id", default_value = "hook")]
        session_id: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// List auto-captured drafts awaiting review, or keep and drop them.
    Review {
        /// Draft ids to keep as tribal memories (comma-separated or repeated).
        #[arg(long, value_delimiter = ',')]
        keep: Vec<String>,
        /// Draft ids to delete (comma-separated or repeated).
        #[arg(long, value_delimiter = ',')]
        drop: Vec<String>,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// List memories.
    List {
        #[arg(long)]
        tier: Option<String>,
        #[arg(long)]
        tag: Option<String>,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Memory store statistics.
    Stats {
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Digest memories for a context window.
    Digest {
        /// Max memories to show.
        #[arg(long, default_value_t = 10)]
        limit: i64,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Promote a memory out of memory/ into a compass or wiki concept.
    Promote {
        /// Memory path.
        path: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Run the decay pass.
    Decay {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Embed memories for semantic recall.
    Embed {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
        #[arg(long = "batch-size", default_value_t = 64)]
        batch_size: i64,
        /// Skip removing embedding rows whose memory file is gone.
        #[arg(long = "no-reap")]
        no_reap: bool,
    },
    /// Batch quality review of drafts.
    #[command(name = "batch-critic")]
    BatchCritic {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Forget a memory.
    Forget {
        /// Memory path.
        memory_path: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Move a memory to a strictly lower tier.
    Demote {
        /// Memory path.
        memory_path: String,
        /// Target tier (drafts, raw or archived); must be below the current one.
        #[arg(long, default_value = "raw")]
        tier: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Purge expired memories.
    Purge {
        /// Delete archived memories older than this.
        #[arg(long = "max-days", default_value_t = 90)]
        max_days: i64,
        /// List candidates without deleting.
        #[arg(long = "dry-run")]
        dry_run: bool,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Consolidate overlapping memories.
    Consolidate {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum WikiGroup {
    /// Plan the wiki and queue page-writing tasks.
    Generate {
        /// Repo name (all repos if omitted).
        #[arg(long)]
        repo: Option<String>,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
        /// Run generation + the critic and print each verdict; write nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Print the critic errors/warnings for each generated concept.
        #[arg(long = "show-rejections")]
        show_rejections: bool,
        /// Queue one wiki-page task per planned page for agent-decoupled writing.
        #[arg(long = "llm")]
        llm: bool,
        /// With --llm, max pages to plan, overview included (at least 1).
        #[arg(long, default_value_t = 10, value_parser = clap::value_parser!(i64).range(1..))]
        pages: i64,
        /// With --llm, instruct writers to include Mermaid diagrams.
        #[arg(long)]
        diagrams: bool,
        /// With --llm, queue a wiki-catalog refinement task first.
        #[arg(long = "refine-catalog")]
        refine_catalog: bool,
        /// With --llm, re-queue every planned page even when unchanged and promoted.
        #[arg(long)]
        force: bool,
    },
    /// Import documents as wiki pages: markdown, PDF and DOCX.
    Import {
        /// File or directory to import; a directory includes its subfolders.
        path: String,
        /// Show what would be imported and write nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// Import documents exactly as written, without redacting private blocks and credential-shaped strings.
        #[arg(long = "no-redact")]
        no_redact: bool,
        /// Store database path (default: the workspace's store).
        #[arg(long, default_value = None)]
        db: Option<String>,
        /// Knowledge bundle override.
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Print an imported document page.
    Show {
        /// Page id, as printed by import and search.
        page_id: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        /// Knowledge bundle override.
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Remove an imported document page with its passages.
    Remove {
        /// Page id, as printed by import and search.
        page_id: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        /// Knowledge bundle override.
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Per-page wiki state.
    Status {
        /// Only pages of this repo.
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Re-queue failed pages.
    Retry {
        #[arg(long)]
        repo: Option<String>,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Export promoted pages as markdown.
    Export {
        /// Directory to write the exported pages into.
        #[arg(long = "dir")]
        out_dir: String,
        /// Overwrite files in an existing non-empty target directory.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Queue an append-only extension of a promoted page.
    Enrich {
        /// Page id (or --all).
        page_id: Option<String>,
        /// Scope the enrichment to one repo.
        #[arg(long)]
        repo: Option<String>,
        /// Queue one enrichment per promoted page across repos.
        #[arg(long)]
        all: bool,
        #[arg(long)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum CompassGroup {
    /// Generate a compass from a call-graph trace.
    Generate {
        /// Module path.
        module: String,
        /// Repo name (auto-inferred if omitted).
        #[arg(long)]
        repo: Option<String>,
        /// Agent-decoupled synthesis with revise loop.
        #[arg(long = "use-llm")]
        use_llm: bool,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
        /// Run generation + the critic and print the result; write nothing.
        #[arg(long = "dry-run")]
        dry_run: bool,
        /// With --use-llm, print every revise cycle's critic verdict.
        #[arg(long = "show-rejections")]
        show_rejections: bool,
    },
    /// List compass guides.
    List {
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Validate compass references against the graph.
    Validate {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Report modules without compass coverage.
    Gaps {
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
    /// Generate a flow compass from a call-graph trace.
    Flow {
        /// Entry symbol.
        entry: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
        #[arg(long = "dry-run")]
        dry_run: bool,
        #[arg(long = "as-workflow")]
        as_workflow: bool,
        /// Cap the --as-workflow steps (at least 1).
        #[arg(long = "max-steps", default_value = "20",
              value_parser = clap::value_parser!(i64).range(1..))]
        max_steps: Option<i64>,
        #[arg(long = "use-llm")]
        use_llm: bool,
        /// Symbol database ID for collision-safe entry resolution.
        #[arg(long = "entry-id")]
        entry_id: Option<String>,
    },
    /// Report flow-compass gaps.
    #[command(name = "flow-gaps")]
    FlowGaps {
        /// Minimum resolved outgoing edges to qualify as a flow (at least 1).
        #[arg(long = "min-edges", default_value_t = 5,
              value_parser = clap::value_parser!(i64).range(1..))]
        min_edges: i64,
        /// Generate a flow compass for each undocumented flow.
        #[arg(long)]
        generate: bool,
        /// With --generate, cap the number of flows generated (0 = all).
        #[arg(long, default_value_t = 0, value_parser = clap::value_parser!(i64).range(0..))]
        limit: i64,
        #[arg(long = "dry-run")]
        dry_run: bool,
        #[arg(long, default_value = None)]
        db: Option<String>,
        #[arg(long, default_value = None)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum SkillGroup {
    /// Generate a SKILL.md from SELECTORS (module, directory prefix, or symbol list).
    Generate {
        /// Module, directory prefix, or symbol list.
        #[arg(required = true)]
        selectors: Vec<String>,
        /// Target directory (default: <workspace>/.agents/skills/cairn-<slug>/).
        #[arg(long)]
        output: Option<String>,
        /// Maximum symbols packaged.
        #[arg(long = "top-k", default_value_t = 20, value_parser = clap::value_parser!(i64).range(1..))]
        top_k: i64,
        /// Maximum memories packaged.
        #[arg(long = "top-n", default_value_t = 5, value_parser = clap::value_parser!(i64).range(1..))]
        top_n: i64,
        /// Repo id for a directory-prefix selector that exists in several repos.
        #[arg(long)]
        repo: Option<String>,
        /// SQLite DB path (default: resolved store).
        #[arg(long)]
        db: Option<String>,
        /// Queue a polish task through the LLM task queue; the completed
        /// result replaces SKILL.md only after the critic gate accepts it.
        #[arg(long)]
        polish: bool,
        /// Knowledge bundle for the packaged memories and the --polish task
        /// (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
}

#[derive(Subcommand)]
pub enum TaskGroup {
    /// List queued tasks.
    List {
        /// pending|in-progress|done|failed|dropped
        #[arg(long, value_parser = crate::dashboard::data::TASK_STATUSES)]
        status: Option<String>,
        /// Filter by task kind.
        #[arg(long)]
        kind: Option<String>,
        /// Filter by task kind prefix (e.g. wiki-page).
        #[arg(long = "kind-prefix")]
        kind_prefix: Option<String>,
        /// Knowledge bundle (default: CAIRN_KNOWLEDGE or the store-adjacent .knowledge).
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Show one task.
    Show {
        task_id: String,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Claim a task.
    Claim {
        task_id: String,
        /// Who/what is claiming this task.
        #[arg(long = "as", default_value = "")]
        assigned_to: String,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Complete a claimed task with a result file.
    Complete {
        task_id: String,
        /// Result text (alternative to --result-file).
        #[arg(long)]
        result: Option<String>,
        /// Read result from this file.
        #[arg(long = "result-file", conflicts_with = "result")]
        result_file: Option<String>,
        /// Claimer identity; must match the task's --as at claim time.
        #[arg(long = "as", default_value = "")]
        claimer: String,
        /// SQLite DB path (default: the resolved store).
        #[arg(long)]
        db: Option<String>,
        #[arg(long)]
        knowledge: Option<String>,
    },
    /// Drop a claimed task.
    Drop {
        task_id: String,
        /// Dropper identity; must match the claimant (or use --force).
        #[arg(long = "as", default_value = "")]
        by: String,
        /// Drop another agent's claimed task.
        #[arg(long)]
        force: bool,
        #[arg(long)]
        knowledge: Option<String>,
    },
}
