# Spec: unified-search

**Status**: done
**Type**: feature
**Tier**: full
**Risk**: medium
**Surfaces**: cli, api, data, perf
**Checks**: `cargo test --workspace --no-fail-fast`

## What
One search replaces seven terminal commands and eight agent tools. A
developer runs `cairn search "QUERY"` and an agent calls the MCP `search`
tool; both return the same single ranked list that spans code, documents
and memories, where every hit says which layer it came from and carries an
id. The user picks how to rank (`hybrid` by default, `semantic`, or
`keyword`) and what to search (`all` by default, `code`, `docs`, or
`memory`). An accepted answer from the route cache is offered first, and
past decisions recorded as tribal memories lift the code hits they point
to, by a bounded amount, naming the memory behind each lift. A committed
benchmark shows whether memory re-ranking helps before it ships. The old
search commands and tools disappear, and nothing in the repo tells a user
or an agent to call them.

## Why
Today an agent must choose among eight search tools that rank differently
and fail differently, and each costs tool-description tokens on every
session; the developer faces seven commands with the same problem.
`cairn semantic` and `semantic_search` are already hybrid, so their names
mislead. Recorded memories never change a ranking: `explore` only lists up
to three of them under their own header. Generated wiki pages are found by
substring only. One search gives the maintainer one ranking path to tune
and measure (intent.md, Problem and Audience).

## Requirements

- **FR-001**: The CLI shall provide `cairn search QUERY` with these options
  and no others: `--mode hybrid|semantic|keyword` (default `hybrid`),
  `--scope code|docs|memory|all` (default `all`), `--all-stores`,
  `--limit N` (integer 1–1000, default 20), `--threshold F` (finite number
  0.0–1.0, default 0.3), `--no-cache`, `--include-callers`, `--kind KIND`,
  `--tier TIER`, `--as-of DATE`, `--include-superseded`, `--json`, `--db
  PATH` and `--knowledge PATH`. An empty or all-whitespace QUERY, an
  unknown mode or scope, a limit outside 1–1000 and a threshold that is
  not a finite number in 0.0–1.0 each exit 2 with an error naming the flag
  and its allowed values or range. A search that returns at least one hit
  exits 0; a search that returns none prints `No results for 'QUERY'.` on
  stderr (and, with `--json`, the JSON document with an empty `hits` list
  on stdout) and exits 1; a missing store exits 1 with the message every
  read command prints today. Copy and output shape are pinned in
  [ux.md](ux.md).
  Grounding: intent.md FR-001 seed and
  `docs/ingest-query-model.md` Query surface row `cairn search "<q>"
  [--mode hybrid|semantic|keyword] [--scope code|docs|memory|all]
  [--all-stores] [--limit N] [--threshold F] [--no-cache] [--json]`;
  today's defaults in `rust/crates/cairn-cli/src/cmds_core/args.rs`
  (`#[arg(long = "limit", default_value_t = 20)]`, `#[arg(long =
  "threshold", default_value_t = 0.3)]`); the no-hit exit 1 in
  `rust/crates/cairn-cli/src/cmds_core/graph_read.rs` (`fn
  no_match(as_json: bool, note: String) -> ExitCode {` … `negative_answer()`);
  usage errors exit 2 in `rust/crates/cairn-cli/src/cmds_core/shared.rs`
  (`ExitCode::from(2)`); the missing-store rule in `docs/cli-reference.md`
  ("No read command creates a store").

- **FR-002**: The system shall rank by mode. `keyword` uses only the
  keyword ranking of each searched layer (BM25 / FTS5, with `*` wildcards
  on code names). `semantic` uses only the vector ranking of each searched
  layer. `hybrid` fuses each layer's keyword and vector rankings by
  reciprocal rank fusion with k = 60. Each keyword and vector ranking
  contributes its top max(50, limit) entries; a code or docs vector entry
  whose cosine similarity is below the threshold is dropped before fusion
  (memories keep their own cutoff, A17), and the threshold has no effect
  in `keyword` mode.
  Grounding: `docs/ingest-query-model.md` Search table (`hybrid` "BM25 and
  vectors fused by RRF", `semantic` "vectors only", `keyword` "BM25 /
  FTS5, with `*` wildcards on names"); `rust/crates/cairn-query/src/tools_search.rs`
  `for (doc_id, fused_score) in rrf_fuse(&[bm25_ids, dense_ids], 60) {`;
  `rust/crates/cairn-query/src/tools_documents/search.rs` `const FUSE_K:
  i64 = 60;`; the top-50 pool in `docs/ingest-query-model.md` Memory and
  the route cache ("their top 50").

- **FR-003**: The system shall search, by scope: `code` — the store's
  symbols; `docs` — imported document passages, knowledge documents and
  generated pages (wiki pages and compass guides) as they are stored
  today; `memory` — memories; `all` — every one of these. Generated pages
  have no vectors today, so they enter `keyword` and `hybrid` searches
  through their keyword ranking only, and a `semantic` search whose scope
  includes docs skips them and adds a note saying so.
  Grounding: `docs/ingest-query-model.md` ("Scope picks the layers:
  `code`, `docs` (passages and derived pages), `memory`, or `all`
  (default)"); intent.md A1; `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs`
  `fn wiki_page_hits(bundle: &Bundle, tokens: &[String]) -> Vec<Concept> {`
  (substring only); `rust/crates/cairn-query/src/tools_documents/search.rs`
  `pub fn search_passages(`; `rust/crates/cairn-query/src/tools_km/knowledge_search.rs`
  `pub fn search_knowledge_docs(`; `rust/crates/cairn-query/src/tools_km/memory_search.rs`
  `pub fn search_memory(`.

- **FR-004**: IF the query cannot be embedded (the backend is
  unavailable, the embedding call fails, or the store holds no vectors for
  the active model) THEN `hybrid` mode shall answer from the keyword
  rankings alone and add a note naming the backend and the reason, and
  `semantic` mode shall fail — exit 1 on the CLI, an error result over MCP
  — with an error naming the backend and the reason. WHERE the active
  backend is the hash embedder, `semantic` and `hybrid` results shall
  carry a note naming the hash backend and saying its vectors reflect
  token overlap only.
  Grounding: intent.md Q-b and Q-c; today's divergence —
  `rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs` `"query embedding
  failed, vector scan skipped: {reason}"` (exit 1) against
  `docs/cli-reference.md` `federated-search` ("embedding-less stores answer
  from BM25"); the hash label in `rust/crates/cairn-query/src/tools_search.rs`
  `"semantic (hash backend)".to_string()`; backend names in
  `rust/crates/cairn-embed/src/lib.rs` `pub fn backend_name() -> String {`.

- **FR-005**: The system shall return one ranked list. Every keyword and
  vector ranking of every searched layer, plus the memory vote list
  (FR-008), is fused into a single list ordered by fused score, highest
  first, ties broken by id in ascending byte order; for scope `all`, any
  pinned route-cache hits (FR-007) come before it; `--limit` caps the
  whole list. The same query, arguments and store
  shall produce the same list, in the same order, on every run.
  Grounding: intent.md Q3 ("one merged ranked list; each hit carries its
  layer tag and id"); `rust/crates/cairn-query/src/tools_search.rs`
  `/// Reciprocal Rank Fusion: score desc, doc-id ascending on ties.`

- **FR-006**: Every hit shall name its layer (`code`, `docs` or `memory`)
  and carry an id with a layer prefix — `sym:` plus the symbol id, `doc:`
  plus the document page id, `#` and the passage index, `wiki:` plus the
  generated page's bundle-relative concept id, `know:` plus the knowledge
  document's concept id, `mem:` plus the memory's bundle-relative concept
  id — and the id of an unchanged item shall be identical across runs. A
  docs passage hit also names its page id and heading path, which
  `wiki_read` accepts; a memory hit also shows its tier, stance and
  refs-verified fraction as memory recall shows them today. The text and
  `--json` shapes are pinned in [ux.md](ux.md).
  Grounding: intent.md A6 and FR-004 seed;
  `rust/crates/cairn-query/src/tools_documents/search.rs` `pub struct
  PassageHit {` (`pub doc_id: String,` `pub passage_index: usize,` `pub
  heading_path: String,`); `rust/crates/cairn-daemon/src/tools.rs`
  `wiki_read` "the text of one section named by its heading path";
  `rust/crates/cairn-query/src/tools_km/tools.rs` `"  [{t} {score},
  refs-verified={refs_display}{prov_tag}{stance_tag}] {}{tag}{stale_tag}"`.

- **FR-007**: WHEN the mode is `hybrid` or `semantic`, the scope is `code`
  or `all`, `--all-stores` is absent and `--no-cache` is absent, the
  system shall consult the route cache before ranking, with today's rules
  (concept match of at least 0.8 and every symbol of the accepted path
  still resolving). On a hit with scope `code` the cached symbols are the
  answer, preceded by a `Cached:` line naming the accepted path; on a hit
  with scope `all` the cached symbols are pinned at the top of the list,
  the full search still runs, and a hit already pinned is not repeated.
  `--no-cache` (MCP `cache=false`) searches afresh. Keyword mode, scopes
  `docs` and `memory`, and `--all-stores` never consult the cache.
  Grounding: intent.md Q-f and A4;
  `rust/crates/cairn-query/src/tools_flow/path_cache.rs` `pub const
  MATCH_THRESHOLD: f64 = 0.8;` and `pub fn cached_search_text(`; the
  `Cached:` line `"Cached: accepted {} path {} (match {:.2}, confirmed {}x,
  reused {}x, since {}); {rerun} searches afresh"`.

- **FR-008**: WHEN the scope includes code and `--all-stores` is absent,
  memories shall re-rank code hits as one more list in the fusion, with
  weight 0.5 against 1.0 for each keyword and vector list. Only the latest
  revision of a `tribal` memory that matches the query and whose every
  file and symbol reference still resolves votes; `raw`, `drafts`,
  `archived` and `pending` memories, `contested` memories and superseded
  revisions never vote; a `tentative` memory's vote counts half. A voting
  memory gives each code candidate it references (by symbol name, or by
  the file the candidate is in) a vote equal to its match score; the
  memory list ranks candidates by their summed votes. A memory vote only
  re-orders candidates already in the top max(50, limit) entries that a
  code keyword or vector list contributes (FR-002) and never adds a hit, so the memory list adds at most 0.5 / 61 to
  any hit's fused score. Every hit that received a vote names each memory
  behind it, with its id, title and stance. The weight is one constant in
  the code, not a user setting.
  Grounding: intent.md Q-g and Q-h; `docs/ingest-query-model.md` Memory
  and the route cache ("It re-orders only the candidates the BM25 and
  vector lists already found (their top 50)", "Its RRF weight starts at
  0.5, against 1.0"); `rust/crates/cairn-query/src/tools_km/memory.rs`
  `pub const TIERS: &[&str] = &["raw", "drafts", "tribal", "archived",
  "pending"];` and `pub const STANCES: &[&str] = &["preferred",
  "tentative", "contested"];`; `rust/crates/cairn-query/src/tools_km/refs.rs`
  `pub fn extract_file_refs(body: &str) -> Vec<String> {` and `pub fn
  extract_symbol_refs(body: &str) -> Vec<String> {`; today's unweighted
  fusion `*scores.entry(doc_id.clone()).or_insert(0.0) += 1.0 / (k +
  position as i64 + 1) as f64;`.

- **FR-009**: `--tier TIER` (one of raw, drafts, tribal, archived,
  pending), `--as-of DATE` (an ISO-8601 date or date-time) and
  `--include-superseded` shall filter memory hits exactly as memory recall
  does today, and shall be accepted only with `--scope memory`; with any
  other scope, or with a tier outside the five names or a date that does
  not parse, the command exits 2 naming the flag. Without these flags,
  memory hits follow today's recall visibility: pending drafts appear only
  for an explicit `--tier pending`, and superseded revisions only with
  `--include-superseded`.
  Grounding: intent.md A5; `rust/crates/cairn-query/src/tools_km/memory_search.rs`
  `pub fn search_memory(` taking `tier: Option<&str>`, `include_superseded:
  bool`, `as_of: Option<&str>`, `"as_of must be an ISO-8601 date, got
  {a:?}"`, `// Drafts answer only an explicit tier=pending ask.` and `if
  !include_superseded && !concept.ext_bool("memory_is_latest").unwrap_or(true)
  {`; `rust/crates/cairn-daemon/src/tools.rs` `recall_memory` parameters
  `tier`, `include_superseded`, `as_of`.

- **FR-010**: `--all-stores` shall search the code layer of every
  registered workspace store and return one merged list in which each hit
  names its workspace; it is accepted only with `--scope code` (any other
  scope exits 2 naming the limit). A store that cannot be searched is
  named in a note (and, with `--json`, in an `errors` map keyed by
  workspace) and never fails the search; in hybrid mode a store without
  vectors answers from its keyword ranking, and in semantic mode (vector
  rankings only, FR-002) it is named as not searched with the reason `no
  vectors for model MODEL`. When no store is registered the command exits
  1 with `No stores are registered.`, when no store could be searched
  it exits 1 with `No store could be searched.`, and when the store
  registry cannot be parsed it exits 1 with `REGISTRY_PATH is not a
  parseable workspace registry (DETAIL)`.
  Grounding: intent.md Q-e, A3 and A12;
  `rust/crates/cairn-query/src/tools_federation.rs` `pub fn
  federated_search_data(query: &str, limit: usize) -> Result<FederatedResult,
  String> {` (`pub errors: Vec<(String, String)>,`); `docs/cli-reference.md`
  federated-search row ("No stores are registered." / "No store could be
  searched." print as `Error:` lines with exit 1).

- **FR-011**: `--include-callers` shall attach to each code hit its own
  one-hop callers and callees (precise edges only, at most 5 each), and
  `--kind KIND` shall keep only code hits of that symbol kind, a
  route-cache answer included (when no cached symbol has that kind the
  search ranks as it would without a cache hit); both are
  accepted only with `--scope code`, and any other scope exits 2 naming the
  flag.
  Grounding: intent.md A9; `rust/crates/cairn-cli/src/cmds_core/args.rs`
  `/// Attach each hit's own 1-hop callers/callees (precise-only, capped at
  5 each).` and `SearchArgs` `#[arg(long = "kind")]`;
  `rust/crates/cairn-daemon/src/tools.rs` `search_symbols` `"kind":
  prop_default("kind", "string", "Filter by symbol kind (function, class,
  ...).",`.

- **FR-012**: The MCP server shall provide one `search` tool whose
  parameters mirror the CLI options — `query` (required), `mode`, `scope`,
  `all_stores`, `limit`, `threshold`, `cache` (boolean, default true; false
  is the CLI's `--no-cache`), `include_callers`, `kind`, `tier`, `as_of`,
  `include_superseded` — with the CLI defaults and limits. For the same
  arguments and store, its result text lists the same hits, ids, order and
  notes as the CLI's text output, spelling flags as parameter names. A bad
  parameter value or combination returns an error result naming the
  parameter and its allowed values; it is never clamped or ignored.
  Grounding: intent.md FR-002 seed; the `{"result": string}` envelope in
  `rust/crates/cairn-daemon/src/tools.rs` `/// The \`{"result": string}\`
  envelope every tool returns as structured content.`; today's `cache`
  parameter `"cache": prop_default("cache", "boolean", "Answer from an
  accepted path (record_memory type=path or flow) when one matches the
  query; false searches afresh.", Value::Bool(true)),`; today's clamping
  `arg_i64_or(args, "limit", 20).clamp(1, 1000)`.

- **FR-013**: Accepted-path memories recorded before this change with tool
  `semantic_search` shall keep answering matching searches through the
  route cache with no data migration. `record_memory` with `type=path`
  shall accept `tool=search` and `tool=explore` (default `explore`) and
  reject any other tool, `semantic_search` included, with the error `tool
  must be explore or search, got "TOOL"`.
  Grounding: intent.md A10 and A11;
  `rust/crates/cairn-query/src/tools_flow/path_cache.rs` `const ALL_TOOLS:
  [&str; 3] = ["story", "explore", "semantic_search"];` and `"tool must be
  explore or semantic_search, got {tool:?}"`; `rust/crates/cairn-daemon/src/tools.rs`
  `let tool = arg_str_or(args, "tool", "explore");`.

- **FR-014**: The commands `cairn semantic`, `cairn federated-search`,
  `cairn ask`, `cairn knowledge search`, `cairn wiki search` and `cairn
  memory search` shall no longer exist (each exits 2 as an unrecognized
  subcommand), and `cairn search` shall have only the FR-001 behavior. The
  MCP tools `search_symbols`, `semantic_search`, `federated_search`,
  `ask_compass`, `search_knowledge`, `wiki_search`, `knowledge_search` and
  `recall_memory` shall no longer exist: `tools/list` returns exactly these
  19 tools — `explore`, `find_definition`, `get_callers`, `get_callees`,
  `impact_analysis`, `path`, `repo_map`, `file_api`, `cross_repo_deps`,
  `visualize_graph`, `trace_flow`, `record_memory`, `knowledge_add`,
  `knowledge_status`, `trace_workflow`, `get_compass`, `generate_flow`,
  `wiki_read`, `search` — and a call to a removed tool returns the error
  result `Unknown tool: NAME`. No alias and no upgrade notice exists.
  Grounding: intent.md Q1, Q-i and FR-009 seed;
  `rust/crates/cairn-cli/src/cmds_core/args.rs` `Search(SearchArgs),`,
  `FederatedSearch(FederatedSearchArgs),`, `Semantic(SemanticArgs),`;
  `rust/crates/cairn-daemon/tests/daemon_tools.rs` `const EXPECTED_TOOLS:
  [&str; 26] = [`; `rust/crates/cairn-daemon/src/tools.rs` `other =>
  Err(ToolFailure(format!("Unknown tool: {other}"))),`.

- **FR-015**: No file in the repository shall tell a user or an agent to
  use a removed command or tool, and every statement of the MCP tool count
  shall say 19. A whole-word search for each of the eight removed MCP tool
  names and for `cairn semantic`, `cairn federated-search`, `cairn ask`,
  `cairn knowledge search`, `cairn wiki search` and `cairn memory search`
  shall match nothing outside: `CHANGELOG.md`; `docs/ingest-query-model.md`;
  `brainstorms/`; `specs/`; `docs/adr/` (dated decision records, kept as
  written); `rust/golden/stores/` and `rust/golden/dump/`
  (frozen corpora and fixture bundles, which are indexed data);
  `rust/crates/cairn-cli/src/agent_install/testdata/` (simulated pre-change
  installs that `install-agents --refresh` must rewrite);
  `rust/golden/search/` (frozen ranking oracles of the retained symbol
  pipeline, whose queries and hits are frozen-corpus symbols); in
  `rust/golden/cli/cases.json`, the labels, arguments and recorded output
  of kept cases that this change does not record or re-record, where the
  name appears only as a frozen-corpus symbol or a seeded memory title
  (for example `callees --json search_symbols`, `impact --json
  search_symbols`, the `viz` dot and json cases, `compass flow build_pack`
  and its variants, `memory list`) — every case this change records or
  re-records is still checked in full; binary files; the route cache's
  legacy-tool key of FR-013; and tests asserting a removed name is
  rejected. This covers the agent templates and skill files, the MCP
  server's tool-routing instructions, `cairn --help` groups, hook hints,
  `cairn doctor` hints, tool descriptions and hint strings, README, docs
  and diagrams, the CLI goldens and the MCP parity goldens, and the
  benchmarks; `docs/cli-reference.md`, `docs/mcp-tools.md` and README
  document `cairn search` and MCP `search` with every FR-001 and FR-012
  option.
  Grounding: intent.md Q1 ("updates every reference: agent templates,
  docs, CLI goldens and parity baselines") and Constraints ("every doc
  stating it must follow"); the tool count in `docs/architecture.md`
  ("exactly 26 tools"), `README.md` ("one MCP server (26 tools)"),
  `docs/mcp-tools.md` (`## The 26 tools by layer`),
  `docs/architecture-diagrams.md` (`#### The 26 tools by layer`);
  `rust/crates/cairn-daemon/src/server.rs` `- meaning: semantic_search`;
  `rust/crates/cairn-cli/src/agent_hooks/search_hint.rs` ``cairn ask
  \"{echo}\"``; `rust/crates/cairn-cli/src/help.rs` `"semantic",`,
  `"federated-search",`, `"ask",`; `rust/crates/xtask/src/flow_bench.rs`
  `const APPROACHES: [&str; 4] = ["story", "ask", "ask-flow", "pack"];`;
  the corpus-symbol case `rust/crates/xtask/src/cli_golden.rs` `&["callees",
  "--json", "search_symbols"],`; seven removed-tool goldens per store under
  `rust/golden/mcp/` (`search_symbols.json`, `semantic_search.json`, …).

- **FR-016**: A search benchmark shall report recall@10 and top-3 hit
  rate, each with memory re-ranking on and off and everything else equal,
  for two query classes: queries that some voting memory touches and
  queries that none touches. recall@10 is, per query, the share of its
  labelled relevant ids found in the first 10 hits, averaged over the
  class; top-3 hit rate is the share of queries in the class with at least
  one relevant id in the first 3 hits. Queries run with the defaults
  (`hybrid`, `all`) and the route cache off. Over a committed fixture —
  the conduit-mini sources plus seeded documents, memories and at least 10
  labelled queries in each class — with the hash embedder, the benchmark
  passes only when recall@10 with re-ranking on is at least the value with
  it off on untouched queries and top-3 hit rate with re-ranking on is
  strictly greater than off on touched queries; this quality gate runs
  inside the workspace test suite, and `cargo xtask search-bench` prints
  the report and exits 1 naming each failed condition. Given a repository
  path, the same command runs a committed cairn-repo query set with the
  configured embedder and only reports: it exits 0 whenever it completes.
  Grounding: intent.md Q2, Q-h and FR-007 seed;
  `rust/crates/xtask/src/flow_bench.rs` `//! \`flow-bench\`: story-to-flow
  benchmark over the conduit-mini fixture`; `rust/golden/bench/README.md`
  ("`conduit-mini/` — a small layered TypeScript API"); intent.md Code
  state ("no `recall@` metric anywhere in `rust/crates/xtask/src`").

## Quality attributes

- **NFR-001**: Privacy — a search shall make no network call other than to
  the configured embeddings server; with the hash embedder it makes none.
  Grounding: intent.md NFR seeds and Constraints ("cairn never calls an
  LLM in-process"); `rust/crates/cairn-embed/src/lib.rs` `"hash" | "local"
  => (EffectiveBackend::Hash, None),`.
- **NFR-002**: Reliability — a layer or store that cannot be searched (an
  unreadable store, a missing bundle, a document store that fails to open)
  shall be named in a note while the other layers still answer; only a
  missing store database ends the search (FR-001).
  Grounding: intent.md NFR seeds; `rust/crates/cairn-daemon/src/tools.rs`
  `"Note: document search is unavailable: the store database could not be
  read ({reason})."`.
- **NFR-003**: Performance — on the committed fixture with the hash
  embedder, the p95 latency of `search` with `--scope all --mode hybrid`
  in a release build shall be at most 50 ms, timed by `cargo xtask
  search-bench` over the fixture queries, each query run at least 5 times
  after one warm-up; the same run prints the p95 of the symbol hybrid
  pipeline that `cairn semantic` ran at Baseline and their ratio as
  information only; the command exits 1 when the bound fails.
  Grounding: intent.md A8 and Performance seed;
  `rust/crates/cairn-query/src/tools_search.rs` `pub fn semantic_search(`
  (the retained pipeline, also called by `rust/crates/cairn-cli/src/pack.rs`
  `cairn_query::tools_search::semantic_search(conn, task, head_limit, 0.3,
  &env)`).
- **NFR-004**: Observability — each CLI or MCP search shall record exactly
  one `tool_metrics` row with tool name `search` (source `cli` or `mcp`),
  status `ok` for answered and no-hit searches; an MCP search in `hybrid`
  or `semantic` mode records the `semantic_backend` event and a no-hit
  search the `empty_result` event with `query_kind` `search`; `cairn
  metrics` reports its empty-result rate from `search` events.
  Grounding: `rust/crates/cairn-cli/src/cmds_core/dispatch.rs` `///
  Record one best-effort \`source='cli'\` row in \`tool_metrics\` when
  telemetry is active.`; `rust/crates/cairn-daemon/src/tools.rs` `if
  call.tool == "semantic_search" {`; `rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs`
  `.get("semantic_search")`.
- **NFR-005**: Compatibility — every kept command and tool shall behave
  as at Baseline: `cargo xtask parity --store self` and `cargo xtask
  cli-golden` replay the goldens of the kept 18 MCP tools and kept CLI
  commands unchanged, except these seven kept CLI golden cases, which are
  re-recorded because their output lists removed subcommands or the old
  telemetry key: `--help`, `search --help`, `knowledge --help`, `memory
  --help`, `wiki --help`, `metrics`, `metrics --quality`; and the gates
  `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  -- -D warnings` and `make gates` pass.
  Grounding: AGENTS.md gates; intent.md Scope out ("Graph queries … kept
  unchanged by the design").

## Scope
- **In**: `cairn search` and MCP `search` (modes, scopes, `--all-stores`,
  limits, notes, failure rules, ids); the route cache inside search;
  memory re-ranking with its bounded weight; the search benchmark with its
  fixture, gate and report; path-memory compatibility; removal of the seven
  CLI and eight MCP search entry points and of every reference to them,
  including agent templates, skill files and evals, MCP instructions, help,
  hooks, docs, diagrams, CLI goldens, MCP parity goldens and the
  flow-bench `ask` approaches.
- **Out**: `cairn read` and MCP `read`, and so the file-context mode of
  `ask_compass` (`cairn context` stays) — the `unified-read` spec. Merging
  the document stores, giving generated pages vectors — the
  `document-store-merge` spec. Graph queries (`explore`, `trace_flow`,
  `callers`, `impact`, …), which stay unchanged. The dashboard search (A7).
  Cross-store search of docs and memory (A3, A12). Every other mapping row
  of `docs/ingest-query-model.md`.

## Assumptions & risks
- Assumption: A1 — `--scope docs` searches today's three document stores
  as they are, fused by RRF; invalidated when `document-store-merge` lands
  first.
- Assumption: A2 — `--scope all` searches every layer and fuses them; the
  `ask` router's intent classification is dropped; invalidated if a
  benchmark query class needs layer routing.
- Assumption: A3 — `--all-stores` covers scope `code` only; other scopes
  exit 2; invalidated if other stores' documents must be searchable
  together.
- Assumption: A4 — a route-cache hit answers directly for scope `code`;
  for scope `all` it is pinned first and the other layers are still
  searched; invalidated if pinned hits crowd out better document hits on
  the benchmark.
- Assumption: A5 — `--tier`, `--as-of`, `--include-superseded` are valid
  only with scope `memory`.
- Assumption: A6 — ids carry a layer prefix and are stable across runs;
  invalidated if `unified-read` needs another form.
- Assumption: A7 — the dashboard search stays as it is.
- Assumption: A8 — hybrid `--scope all` release p95 stays within 50 ms
  on the fixture; the 2× ratio to the symbol hybrid p95 was dropped
  because a scope-all search reads every layer while the symbol pipeline
  reads one, so on the small fixture the ratio measured about 40× at a
  9.5 ms p95; invalidated if the fixture grows enough to make 50 ms
  unrepresentative.
- Assumption: A9 — `--include-callers` carries over, scope `code` only.
- Assumption: A10 — path memories stored with `tool: semantic_search` stay
  valid with no migration.
- Assumption: A11 — `record_memory type=path` accepts `search` and
  `explore`; new `semantic_search` records are rejected.
- Assumption: A12 — `cairn ask --all-repos` is dropped with no replacement.
- Assumption: the cross-encoder rerank behind the `local-embed` feature
  keeps working for scope `code`, switched by `CAIRN_RERANK` as today;
  invalidated if a default build ships a reranker.
- Assumption: A13 — `--db`, `--knowledge` and `--kind` (scope `code`)
  carry over from the removed commands; `--refresh`/`--no-refresh` of the
  old `cairn search`, and the MCP `compact` and `rerank` parameters, do
  not; invalidated if a template or user workflow depends on them.
- Assumption: A14 — `--mode` alone decides fusion; search no longer reads
  `CAIRN_FUSION`; invalidated if an operator needs the global switch.
- Assumption: A15 — the route cache is skipped in keyword mode, for scopes
  `docs` and `memory`, and with `--all-stores`, so exact-name lookups stay
  deterministic and caches stay per store; invalidated if accepted paths
  must answer keyword searches.
- Assumption: A16 — memory votes touch code hits only (memories reference
  files and symbols); "every reference still resolves" means a
  refs-verified fraction of 1.0 with at least one reference; only the
  latest revision votes; with `--all-stores` no memory votes; invalidated
  if the benchmark shows docs hits need memory votes.
- Assumption: A17 — memory hits keep memory recall's own vector cutoff
  (`const THRESHOLD: f64 = 0.1;` in `memory_search.rs`), so `--threshold`
  does not apply to them; invalidated if users expect `--threshold` to
  narrow memories.
- Assumption: A18 — generated pages (wiki pages and compass guides) share
  the `wiki:` prefix and are keyword-ranked only; invalidated when
  `document-store-merge` gives them vectors.
- Assumption: A19 — MCP `search` rejects bad values instead of clamping
  them as neighboring tools do, so CLI and MCP agree; invalidated if
  agents commonly send out-of-range limits.
- Assumption: A20 — the benchmark's quality gate runs in the workspace
  test suite while its latency bound runs only in `cargo xtask
  search-bench`, because timing is noisy under parallel test load;
  invalidated if CI must gate latency.
- Assumption: A21 — flow-bench drops its `ask` and `ask-flow` approaches
  and their baseline entries rather than replacing them; invalidated if
  the comparison is still wanted.
- Assumption: A22 — a no-hit search exits 1 in text and JSON modes, as
  the old `cairn search` did; invalidated if scripts need exit 0 on empty
  JSON.
- Risk: the hash embedder's token-overlap vectors may leave no weight at
  which top-3 improves on touched queries, so re-ranking cannot ship —
  mitigation: the gate fails loudly with both numbers; the weight is one
  constant to tune, and a failing gate goes back to the user before
  approval of the build.
- Risk: frozen oracles name removed tools (`rust/golden/mcp/semantic_search.json`
  backs `rust/golden/search/README.md` "`spike_queries` holds the captured
  query / response pairs this store must serve golden-equal") — mitigation:
  tech.md decides how the retained symbol pipeline keeps its golden
  coverage before any golden is deleted.
- Risk: broad reference churn (agent templates, skill evals checked by
  `cargo xtask skill-evals`, generated module and flow maps checked by
  `make gates`) can leave a ratchet red — mitigation: FR-015's search is
  run as a test, and `make gates` is part of NFR-005.
- Risk: `cargo test -p cairn-embed --lib` failed once under parallel load
  in discover (intent.md Constraints) — mitigation: re-run alone before
  treating it as a regression.
- Risk: a clean break breaks user scripts and installed agent configs —
  mitigation: confirmed by the user; `install-agents --refresh` rewrites
  the templates.
