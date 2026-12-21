# Intent: unified-search

**Type**: feature
**Baseline**: 0.26.1 @ 73645bef
**Created**: 2026-12-21
<!-- Type: feature | bugfix | hotfix | refactor | upgrade (inherited by
     spec.md). Baseline: repo version @ HEAD sha when discover scouted the
     codebase (or none @ - without git). Optional: add a line `**Follows**: <spec>`
     naming the sibling specs/ directory this work continues. -->

The discover artifact — what the user wants and why, grounded in the repo,
before any contract file is authored.

## Problem

The user's request: run the first follow-up spec of
`docs/ingest-query-model.md`, named there as "`unified-search` — `cairn
search` and MCP `search` with modes, scopes, route cache and memory
re-ranking, replacing the seven search entry points".

The user confirmed the design in that doc on 2026-12-21: one search over
every layer with three modes (`hybrid` default, `semantic`, `keyword`),
scopes `code`, `docs`, `memory`, `all`, the route cache consulted first, and
memories re-ranking hits with a bounded weight. Old names are removed with
no aliases and no upgrade notice.

Cost of the status quo, each read in the repo at the baseline:

- Seven CLI search entry points rank differently: `cairn search` (symbol
  FTS), `cairn semantic` (hybrid over symbols), `cairn federated-search`,
  `cairn ask` (intent router), `cairn knowledge search`, `cairn wiki search`
  and `cairn memory search`.
- Eight MCP tools search: `search_symbols`, `semantic_search`,
  `federated_search`, `ask_compass`, `search_knowledge`, `wiki_search`,
  `knowledge_search` and `recall_memory`. An agent must pick among them, and
  each costs tool-description tokens on every session.
- `cairn semantic` and MCP `semantic_search` are already hybrid; the name
  misleads.
- Failure differs: `cairn semantic` exits 1 when the query cannot be
  embedded; `federated_search` falls back to BM25 (docs/cli-reference.md,
  Query).
- Memory never affects ranking: `explore` only lists up to three tribal
  memories under its own header.
- Generated wiki pages are found by substring only (`wiki_page_hits`).

## Audience

- AI coding agents over MCP: one `search` tool replaces eight, so the agent
  chooses scope and mode instead of a tool.
- Developers and product owners at the terminal: one `cairn search` with
  the same results as the MCP tool.
- The user as maintainer: one ranking path to tune and benchmark.

## Constraints

- Rust workspace, manifest at the repo root, crates under `rust/`
  (AGENTS.md).
- Gates (AGENTS.md): `cargo fmt --all -- --check`; `cargo clippy --workspace
  --all-targets -- -D warnings`; `make gates`; `cargo xtask parity --store
  self && cargo xtask cli-golden`.
- cairn never calls an LLM in-process (docs/architecture.md, What cairn is).
  Search MUST work with no LLM and with the default hash embedder.
- Clean break, confirmed by the user: replaced names stop working in the
  release that ships the change; no aliases; no upgrade notice;
  `install-agents --refresh` rewrites agent templates.
- The MCP server exposes exactly 26 tools today (docs/architecture.md,
  Surfaces; 26 names in `rust/crates/cairn-daemon/src/tools.rs`). The count
  changes with this spec and every doc stating it must follow.
- Checks: `cargo test --workspace --no-fail-fast` — exit 0 (68 test
  targets). An earlier run failed `-p cairn-embed --lib` once; it passed
  alone and on the full re-run, so it is likely flaky under parallel load.

## Code state

- `rust/crates/cairn-query/src/tools_search.rs` — `pub fn rrf_fuse(rankings: &[Vec<String>], k: i64) -> Vec<(String, f64)> {` — unweighted: `*scores.entry(doc_id.clone()).or_insert(0.0) += 1.0 / (k + position as i64 + 1) as f64;`
- `rust/crates/cairn-query/src/tools_search.rs` — symbol hybrid fuses BM25 top 30 with dense hits: `&& let Ok(sparse) = search_symbols(conn, query, None, 30)` … `for (doc_id, fused_score) in rrf_fuse(&[bm25_ids, dense_ids], 60) {`
- `rust/crates/cairn-query/src/tools_search.rs` — `pub fn search_symbols(` … `/// Search symbols by name/docstring, ranked by bm25, with the LIKE fallback and` `/// non-prefix LIKE merge.`
- `rust/crates/cairn-query/src/tools_documents/search.rs` — `//! Passage search: the keyword ranking, the meaning ranking, and their fusion.` with `const FUSE_K: i64 = 60;` and `pub fn search_passages(`
- `rust/crates/cairn-query/src/tools_km/knowledge_search.rs` — `pub fn search_knowledge_docs(`
- `rust/crates/cairn-query/src/tools_km/memory_search.rs` — `//! Memory search: bi-temporal visibility, lexical and semantic fusion, recall references.` and `pub fn search_memory(` taking `tier: Option<&str>`, `include_superseded: bool`, `as_of: Option<&str>`
- `rust/crates/cairn-query/src/tools_km/memory.rs` — `pub const TIERS: &[&str] = &["raw", "drafts", "tribal", "archived", "pending"];`; stance is stored as `extensions.push(("memory_stance".into(), ys(s)));`
- `rust/crates/cairn-query/src/tools_km/refs.rs` — memory code references come from the body: `pub fn extract_file_refs(body: &str) -> Vec<String> {` and `pub fn extract_symbol_refs(body: &str) -> Vec<String> {`; `pub fn symbol_exists(conn: &Connection, name: &str) -> Result<bool, rusqlite::Error> {`
- `rust/crates/cairn-query/src/tools_flow.rs` — `/// \`explore\`: source, call paths, blast radius, dispatch, tribal memory;` attaching `let tribal: Vec<_> = tribal.into_iter().take(3).collect();`
- `rust/crates/cairn-query/src/tools_flow/path_cache.rs` — `pub const MATCH_THRESHOLD: f64 = 0.8;` and `const ALL_TOOLS: [&str; 3] = ["story", "explore", "semantic_search"];`
- `rust/crates/cairn-query/src/tools_federation.rs` — `pub fn federated_search_data(query: &str, limit: usize) -> Result<FederatedResult, String> {` fusing with `rrf_fuse(&rankings, 60)`
- `rust/crates/cairn-query/src/tools_km/tools.rs` — `pub fn route_query(conn: &Connection, bundle: &Bundle, query: &str) -> RouteOutcome {` starting `let (intent, layer) = classify_intent(query);`; both `ask_compass` and CLI `ask` call it
- `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs` — `fn wiki_page_hits(bundle: &Bundle, tokens: &[String]) -> Vec<Concept> {`
- `rust/crates/cairn-daemon/src/tools.rs` — dispatch arms `"search_symbols" =>`, `"semantic_search" =>`, `"recall_memory" =>`, `"knowledge_search" =>`, `"search_knowledge" =>`, `"ask_compass" =>`, `"federated_search" =>`, `"wiki_search" =>`
- `rust/crates/cairn-cli/src/cmds_core/args.rs` — `Search(SearchArgs),`, `FederatedSearch(FederatedSearchArgs),`, `Semantic(SemanticArgs),`
- `rust/crates/xtask/src/flow_bench.rs` — `//! \`flow-bench\`: story-to-flow benchmark over the conduit-mini fixture (step recall and precision,`; no search benchmark exists (no `recall@` metric anywhere in `rust/crates/xtask/src`)

## Questions

Settled by the confirmed design (`docs/ingest-query-model.md`, Query):

- Q-a: Modes — answered (brief): `hybrid` (default, BM25 + vectors by RRF),
  `semantic` (vectors only), `keyword` (BM25/FTS5 with `*` wildcards).
- Q-b: Failure — answered (brief): `hybrid` falls back to keyword with a
  note; `semantic` fails with an error naming the backend.
- Q-c: `semantic` with the hash embedder — answered (brief): stays
  available; results carry a note naming the backend.
- Q-d: Scopes — answered (brief): `code`, `docs`, `memory`, `all`
  (default); results merge by RRF and each names its layer and an id.
- Q-e: `--all-stores` — answered (brief): replaces `federated-search`.
- Q-f: Route cache — answered (brief): consulted first with today's rules
  (cosine ≥ 0.8, every symbol resolves); `--no-cache` skips it.
- Q-g: Memory re-rank — answered (brief): memories are one more RRF list;
  each matching memory votes for the files and symbols it references,
  weighted by its match score; only `tribal` memories whose references
  still resolve vote; `contested` never votes; `tentative` votes at half
  weight; drafts and archived never vote; every boosted hit names the
  memory behind it.
- Q-h: Memory weight — answered (brief): memory re-orders only candidates
  in the BM25 and vector top 50, never adds a hit; RRF weight 0.5 against
  1.0; one tunable constant; ships only if recall@10 does not drop on
  queries no memory touches and top-3 hit rate improves on queries a memory
  touches.
- Q-i: Clean break — answered (brief): no aliases, no upgrade notice.

Open frontier:

Round 1 (2026-12-21):

- Q1: Remove the old entry points now? — answered: yes. This spec removes
  the seven CLI and eight MCP search entry points and updates every
  reference: agent templates, docs, CLI goldens and parity baselines.
- Q2: Benchmark corpus — answered: both. A committed fixture
  (conduit-mini plus seeded documents, memories and labelled queries) runs
  as the gate with the hash embedder; an optional local run over the cairn
  repo with a configured embedder reports only and gates nothing.
- Q3: Result shape — answered: one merged ranked list; each hit carries
  its layer tag and id.
- A1–A8 — assumed: accepted by the user in one answer; listed under
  Assumptions.

Round 2 (2026-12-21), opened by Q1's removal:

- A9–A12 — assumed: accepted by the user in one answer; listed under
  Assumptions.

## Scope out

- `cairn read` and MCP `read` — the `unified-read` spec.
- Merging the document stores and retiring `knowledge_embeddings` — the
  `document-store-merge` spec.
- Graph queries (`explore`, `trace_flow`, `callers`, `impact`, …) — kept
  unchanged by the design.

## Assumptions

- A1: `--scope docs` searches today's three document stores (imported
  passages, knowledge documents, generated wiki pages) as they are, fused
  by RRF; invalidated when `document-store-merge` lands first.
- A2: `--scope all` searches every layer and fuses them; the `ask`
  router's intent classification is dropped; invalidated if a benchmark
  query class needs layer routing.
- A3: `--all-stores` covers scope `code` only; other scopes with
  `--all-stores` exit 2 with a usage error naming the limit; invalidated
  if other stores' documents must be searchable together.
- A4: a route-cache hit answers directly for scope `code`, as today; for
  scope `all` it is pinned first and the other layers are still searched;
  invalidated if pinned hits crowd out better document hits on the
  benchmark.
- A5: `--tier`, `--as-of` and `--include-superseded` carry over from
  `recall_memory` and are valid only with scope `memory`; other scopes
  reject them with a usage error.
- A6: result ids carry a layer prefix (`sym:`, `doc:`, `wiki:`, `know:`,
  `mem:`) and are stable across runs; invalidated if `unified-read` needs
  another form.
- A7: the dashboard search stays as it is; a later spec moves it.
- A8: on the fixture, hybrid `--scope all` p95 latency stays within 2x of
  today's `cairn semantic` p95; invalidated if the fixture is too small to
  measure.
- A9: `--include-callers` (only on `cairn semantic` today) carries over
  to `cairn search`, valid only with scope `code`.
- A10: path memories stored with `tool: semantic_search` stay valid and
  answer the new `search`; no data migration. `path_cache.rs` keys on
  `const ALL_TOOLS: [&str; 3] = ["story", "explore", "semantic_search"];`.
- A11: `record_memory type=path` accepts `tool=search` and `explore`; a new
  record with `tool=semantic_search` is rejected. Today `path_cache.rs`
  rejects anything else with `"tool must be explore or semantic_search, got {tool:?}"`.
- A12: `cairn ask --all-repos` (all layers across stores) is dropped with
  no replacement; cross-store search is scope `code` only (A3).
- The cross-encoder rerank behind the `local-embed` feature keeps working
  for scope `code` as it does today; invalidated if a default build ships a
  reranker.

## FR seeds

- **FR-001**: The CLI shall provide `cairn search QUERY` with
  `--mode hybrid|semantic|keyword`, `--scope code|docs|memory|all`,
  `--all-stores`, `--limit`, `--threshold`, `--no-cache` and `--json`.
- **FR-002**: The MCP server shall provide one `search` tool with the same
  parameters and results as the CLI.
- **FR-003**: Hybrid mode shall fall back to keyword ranking with a note
  when the query cannot be embedded; semantic mode shall fail with an error
  naming the backend.
- **FR-004**: Every hit shall name its layer and carry an id.
- **FR-005**: The route cache shall be consulted before ranking unless
  `--no-cache`.
- **FR-006**: Tribal memories shall re-rank candidates with a bounded RRF
  weight, and every boosted hit shall name the memory behind its boost.
- **FR-007**: A benchmark shall report recall@10 and top-3 hit rate with
  and without memory re-ranking, over a committed fixture as the gate and,
  optionally, over the cairn repo as a report.
- **FR-008**: Results from several layers shall form one ranked list.
- **FR-009**: The seven old CLI search commands and the eight old MCP
  search tools shall no longer exist, and no agent template, doc, golden or
  baseline shall name them.
- **NFR seeds**: privacy — no network call beyond the configured
  embeddings server; reliability — a missing layer or store is named in a
  note, never a failure of the whole search; performance — see the latency
  assumption; observability — each search records one `tool_metrics` row as
  today's tools do; accessibility — none, terminal and MCP text only.
- **Performance seed**: hybrid `--scope all` p95 within 2x of today's
  `cairn semantic` p95 on the fixture (A8).
