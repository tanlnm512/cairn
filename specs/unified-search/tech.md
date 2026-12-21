# Tech: unified-search

**Spec**: [spec.md](spec.md)
**Baseline**: 0.26.1 @ 73645bef
<!-- Full-tier design contract. Every file path and symbol cited below was
     read or grepped in the authoring session at HEAD 73645bef (still the
     intent Baseline). -->

## Code state
```text
item 1: "FR-001 — one `cairn search` CLI with modes, scopes and the FR-001 flags"
  evidence:   rust/crates/cairn-cli/src/cmds_core/args.rs:34 `    Search(SearchArgs),`
              rust/crates/cairn-cli/src/cmds_core/args.rs:237 `pub struct SearchArgs {` (fields `pattern`, `kind`, `db`, `as_json`, `refresh`, `no_refresh`)
              rust/crates/cairn-cli/src/cmds_core/graph_read.rs:261 `pub(super) fn search(args: SearchArgs) -> ExitCode {`
              rust/crates/cairn-cli/src/cmds_core/graph_read.rs:38 `fn no_match(as_json: bool, note: String) -> ExitCode {`
              rust/crates/cairn-cli/src/cmds_core/shared.rs:95 `pub fn usage_error(message: &str) -> ExitCode {` (exit 2)
              rust/crates/cairn-cli/src/cmds_core/shared.rs:144 `pub(super) fn read_or_exit(db: &str) -> Result<Connection, ExitCode> {` (missing store: "no graph DB at {db} — run `cairn build` first")
  status:     PARTIAL — `cairn search` exists but is a symbol-name lookup with none of the FR-001 flags
  verify:     rg -n "pub struct SearchArgs" -A20 rust/crates/cairn-cli/src/cmds_core/args.rs
  gap:        new SearchArgs (query, mode, scope, all-stores, limit, threshold, no-cache, include-callers, kind, tier, as-of, include-superseded, json, db, knowledge) and a handler over the shared core

item 2: "FR-002 — modes over per-layer keyword and vector rankings, k = 60, top max(50, limit)"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:375 `pub fn rrf_fuse(rankings: &[Vec<String>], k: i64) -> Vec<(String, f64)> {` — unweighted: `*scores.entry(doc_id.clone()).or_insert(0.0) += 1.0 / (k + position as i64 + 1) as f64;`
              rust/crates/cairn-query/src/tools_search.rs:704 `        && let Ok(sparse) = search_symbols(conn, query, None, 30)` (BM25 pool fixed at 30)
              rust/crates/cairn-query/src/tools_search.rs:562 `fn dense_retrieve(` (private; pool = limit unless rerank)
              rust/crates/cairn-query/src/tools_documents/search.rs:33 `const FUSE_K: i64 = 60;` and :160 `    let fused = rrf_fuse(&[keyword_keys, meaning_keys], FUSE_K);`
              rust/crates/cairn-query/src/tools_km/knowledge_search.rs:111 `pub(super) fn lexical_search(` and :322 `fn semantic_knowledge_search(` (vector hits only appended when lexical is short)
              rust/crates/cairn-query/src/tools_km/memory_search.rs:230 `        for (cid, _score) in rrf_fuse(&[lexical_ids, semantic_ids], 60) {` (scores discarded)
  status:     PARTIAL — every layer has a keyword and (except generated pages) a vector leg, but they are fused per tool, pool sizes differ, and no ranking is exposed separately
  verify:     rg -n "rrf_fuse\(" rust/crates/cairn-query/src
  gap:        per-layer ranking functions returning the separate keyword and vector lists at pool max(50, limit); one weighted RRF over all lists

item 3: "FR-003 — scopes code, docs (passages, knowledge docs, generated pages), memory, all"
  evidence:   rust/crates/cairn-query/src/tools_documents/search.rs:39 `pub fn search_passages(`
              rust/crates/cairn-query/src/tools_km/knowledge_search.rs:45 `pub fn search_knowledge_docs(`
              rust/crates/cairn-query/src/tools_km/memory_search.rs:143 `pub fn search_memory(`
              rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:31 `fn wiki_page_hits(bundle: &Bundle, tokens: &[String]) -> Vec<Concept> {` (substring over `wiki/pages/`, CLI crate only)
              rust/crates/cairn-query/src/tools_km/compass_module.rs:33 `    for cid in bundle.list_concepts(Some("compass/")) {`
  status:     PARTIAL — each store is searchable alone; nothing searches them together; the generated-page ranking lives in the CLI crate
  verify:     rg -n "fn wiki_page_hits|pub fn search_passages|pub fn search_knowledge_docs|pub fn search_memory" rust/crates
  gap:        a generated-page keyword ranking (wiki pages and compass guides) inside cairn-query; scope dispatch

item 4: "FR-004 — hybrid falls back to keyword with a note; semantic fails naming the backend; hash note"
  evidence:   rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs:117 `            "query embedding failed, vector scan skipped: {reason}"` (exit 1)
              rust/crates/cairn-query/src/tools_search.rs:370 `pub fn take_dense_error() -> Option<String> {`
              rust/crates/cairn-query/src/tools_search.rs:547 `        "semantic (hash backend)".to_string()`
              rust/crates/cairn-embed/src/lib.rs:590 `pub fn embed_query(env: &SemanticEnv, text: &str) -> Result<(Vec<u8>, usize), String> {`
              rust/crates/cairn-embed/src/lib.rs backend_name: `config_value("CAIRN_EMBED_BACKEND")` … `.unwrap_or_else(|| "local".to_string())`
  status:     PARTIAL — the failure reason is captured thread-locally; each caller decides differently
  verify:     rg -n "take_dense_error|query embedding failed" rust/crates
  gap:        embed the query once per search and branch on mode; the two notes and the semantic error copy of ux.md

item 5: "FR-005 — one merged list, ties by id, deterministic"
  evidence:   rust/crates/cairn-query/src/tools_search.rs:374 `/// Reciprocal Rank Fusion: score desc, doc-id ascending on ties.`
  status:     PARTIAL — the tie rule exists for one fusion; no cross-layer list
  verify:     rg -n "Reciprocal Rank Fusion" rust/crates/cairn-query/src/tools_search.rs
  gap:        weighted fusion over prefixed ids, pinned cache hits first, `--limit` over the whole list

item 6: "FR-006 — layer tag and prefixed id on every hit"
  evidence:   rust/crates/cairn-query/src/tools_documents/search.rs:16 `pub struct PassageHit {` (`pub doc_id: String,` `pub passage_index: usize,` `pub heading_path: String,`)
              rust/crates/cairn-query/src/tools_km/bundle.rs:212 `pub const DOCUMENT_PAGES_PREFIX: &str = "wiki/documents/";`
              rust/crates/cairn-query/src/tools_documents.rs:14 `pub const EXCERPT_CHARS: usize = 200;` and :23 `pub fn excerpt(text: &str) -> String {`
              rust/crates/cairn-query/src/tools_km/tools.rs:116 `            "  [{t} {score}, refs-verified={refs_display}{prov_tag}{stance_tag}] {}{tag}{stale_tag}",`
  status:     NOT_STARTED — no tool prints a layer or a stable prefixed id
  verify:     rg -n "sym:|mem:|know:" rust/crates/cairn-query/src
  gap:        SearchHit model with layer, id, title, location, via lists, boosted_by, excerpt and per-layer fields

item 7: "FR-007 — route cache consulted first (code, all)"
  evidence:   rust/crates/cairn-query/src/tools_flow/path_cache.rs:20 `pub const MATCH_THRESHOLD: f64 = 0.8;`
              rust/crates/cairn-query/src/tools_flow/path_cache.rs:505 `pub(crate) fn lookup_query(` (returns the private `Hit` with `located` rows)
              rust/crates/cairn-query/src/tools_flow/path_cache.rs:735 `pub fn cached_search_text(` rendering `"=== semantic_search: \"{query}\" (cached path, {} match(es)) ==="`
              rust/crates/cairn-query/src/tools_flow/path_cache.rs:88 `            "Cached: accepted {} path {} (match {:.2}, confirmed {}x, reused {}x, since {}); {rerun} searches afresh",`
              rust/crates/cairn-query/src/tools_flow.rs:9 `mod path_cache;` and :19 `pub use path_cache::{`
  status:     PARTIAL — lookup exists; only a prose answer is public
  verify:     rg -n "pub fn cached_search_text|pub\(crate\) fn lookup_query" rust/crates/cairn-query/src/tools_flow/path_cache.rs
  gap:        a public structured lookup (provenance plus located symbol rows) the search core can pin or answer from

item 8: "FR-008 — memory votes as one more RRF list, weight 0.5"
  evidence:   rust/crates/cairn-query/src/tools_km/memory.rs:19 `pub const STANCES: &[&str] = &["preferred", "tentative", "contested"];`
              rust/crates/cairn-query/src/tools_km/refs.rs:58 `pub fn extract_file_refs(body: &str) -> Vec<String> {` and :76 `pub fn extract_symbol_refs(body: &str) -> Vec<String> {`
              rust/crates/cairn-query/src/tools_km/scoring.rs:18 `pub fn graph_verification(concept: &Concept, conn: &Connection) -> Result<f64, rusqlite::Error> {` (returns 0.5 when a body has no refs)
              rust/crates/cairn-query/src/tools_flow.rs `    let tribal: Vec<_> = tribal.into_iter().take(3).collect();` (intent Code state; explore only lists memories)
  status:     NOT_STARTED — no ranking reads memories
  verify:     rg -n "memory_stance|graph_verification" rust/crates/cairn-query/src/tools_km
  gap:        voter selection, per-candidate vote sums, weighted list, boosted_by attribution

item 9: "FR-009 — tier / as-of / include-superseded with scope memory"
  evidence:   rust/crates/cairn-query/src/tools_km/memory_search.rs:143 `pub fn search_memory(` (`tier: Option<&str>`, `include_superseded: bool`, `as_of: Option<&str>`)
              rust/crates/cairn-query/src/tools_km/memory_search.rs `            .ok_or_else(|| ToolError(format!("as_of must be an ISO-8601 date, got {a:?}")))?,`
              rust/crates/cairn-query/src/tools_km/memory_search.rs:258 `    const THRESHOLD: f64 = 0.1;`
  status:     DONE in the memory layer; NOT_STARTED as search flags
  verify:     rg -n "fn visible\(|const THRESHOLD" rust/crates/cairn-query/src/tools_km/memory_search.rs
  gap:        flag validation in the search request; the memory layer reuses `visible`

item 10: "FR-010 — --all-stores over every registered store, code only"
  evidence:   rust/crates/cairn-query/src/tools_federation.rs:107 `pub fn federated_search_data(query: &str, limit: usize) -> Result<FederatedResult, String> {`
              rust/crates/cairn-query/src/tools_federation.rs:57 `fn search_store(` (semantic when the store has embeddings, else BM25 only)
              rust/crates/cairn-query/src/tools_federation.rs:20 `    pub errors: Vec<(String, String)>,`
              rust/crates/cairn-store/src/paths.rs:116 `pub fn load_registry() -> BTreeMap<String, String> {`
  status:     PARTIAL — the walk, store classification and error capture exist; ranking is per-store semantic only
  verify:     rg -n "fn search_store|pub fn federated_search_data" rust/crates/cairn-query/src/tools_federation.rs
  gap:        per-store code rankings by mode, fused as one list with workspace attribution

item 11: "FR-011 — --include-callers and --kind, scope code"
  evidence:   rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs:213 `fn attach_neighbors(conn: &Connection, id: &str) -> (Vec<Value>, Vec<Value>) {` (CLI crate, `cairn_query::graph::get_callers(conn, "", false, 5, Some(id))`)
              rust/crates/cairn-query/src/graph.rs:337 `pub fn get_callers(` and :372 `pub fn get_callees(`
              rust/crates/cairn-query/src/tools_search.rs:161 `pub fn search_symbols(` (takes `kind: Option<&str>`)
  status:     PARTIAL — both exist on separate commands
  verify:     rg -n "fn attach_neighbors" rust/crates/cairn-cli/src
  gap:        neighbor attachment inside cairn-query so CLI and MCP render it identically

item 12: "FR-012 — one MCP `search` tool"
  evidence:   rust/crates/cairn-daemon/src/tools.rs:394 `fn catalog_entries() -> Vec<Tool> {`
              rust/crates/cairn-daemon/src/tools.rs:756 `pub fn dispatch(ctx: &ToolCtx, name: &str, args: &Value) -> Result<String, ToolFailure> {`
              rust/crates/cairn-daemon/src/tools.rs:775 `            let limit = arg_i64_or(args, "limit", 20).clamp(1, 1000) as usize;`
              rust/crates/cairn-daemon/src/tools.rs:1168 `        other => Err(ToolFailure(format!("Unknown tool: {other}"))),`
  status:     NOT_STARTED
  verify:     rg -n '"search" =>' rust/crates/cairn-daemon/src/tools.rs
  gap:        catalog entry, strict argument parsing, dispatch arm over the shared core

item 13: "FR-013 — path memories with tool semantic_search keep answering; record accepts search|explore"
  evidence:   rust/crates/cairn-query/src/tools_flow/path_cache.rs:29 `const ALL_TOOLS: [&str; 3] = ["story", "explore", "semantic_search"];`
              rust/crates/cairn-query/src/tools_flow/path_cache.rs:682 `    if !matches!(tool, "explore" | "semantic_search") {` / :684 `            "tool must be explore or semantic_search, got {tool:?}"`
              rust/crates/cairn-daemon/src/tools.rs:1011 `                    let tool = arg_str_or(args, "tool", "explore");`
  status:     NOT_STARTED
  verify:     rg -n "ALL_TOOLS|tool must be" rust/crates/cairn-query/src/tools_flow/path_cache.rs
  gap:        accept `search`, keep the legacy key for lookup only, new error copy

item 14: "FR-014 — the old entry points no longer exist; 19 tools"
  evidence:   rust/crates/cairn-cli/src/cmds_core/args.rs:43 `    FederatedSearch(FederatedSearchArgs),` / :45 `    Semantic(SemanticArgs),` / :60 `    Ask(AskArgs),`
              rust/crates/cairn-cli/src/cmds_knowledge/args.rs:181 `    Search {` (knowledge) / :361 `    Search {` (memory) / :553 `    Search {` (wiki)
              rust/crates/cairn-daemon/src/tools.rs:758 `        "search_symbols" => {` :772 `        "semantic_search" => {` :959 `        "recall_memory" => {` :1054 `        "knowledge_search" => {` :1094 `        "search_knowledge" => km::search_knowledge(` :1103 `        "ask_compass" => {` :1130 `        "federated_search" => federations::federated_search_text(` :1136 `        "wiki_search" => {`
              rust/crates/cairn-daemon/tests/daemon_tools.rs:13 `const EXPECTED_TOOLS: [&str; 26] = [`
  status:     NOT_STARTED
  verify:     rg -n '^\s+"[a-z_]+" =>' rust/crates/cairn-daemon/src/tools.rs
  gap:        delete the arms, catalog entries, CLI variants and their handlers

item 15: "FR-015 — no file names a removed entry point; counts say 19"
  evidence:   rust/crates/cairn-daemon/src/server.rs:69 `- exact name: find_definition; partial or wildcard: search_symbols` … :77 `- imported documents: wiki_search, wiki_read`
              rust/crates/cairn-cli/src/agent_hooks/search_hint.rs:102 `         \`cairn ask \"{echo}\"\` or MCP explore gathers context. Keep grep for literal text."`
              rust/crates/cairn-cli/src/cmds_doctor/store_checks.rs:641 `                "read memories through explore / recall_memory so lookups record \`
              rust/crates/cairn-query/src/tools_nav.rs:177 `                 Try search_symbols(\"{name}\") to find near matches."`
              rust/crates/cairn-query/src/tools_flow.rs:291 `            "No symbols matching '{query}'. Try a broader query or use search_symbols."`
              rust/crates/cairn-cli/src/help.rs:62-78 group entries `"search",` `"semantic",` `"federated-search",` `"ask",`
              rust/crates/xtask/src/flow_bench.rs:22 `const APPROACHES: [&str; 4] = ["story", "ask", "ask-flow", "pack"];`
              rust/crates/xtask/src/parity.rs:28 `const SORT_LINES_TOOLS: [&str; 3] = ["search_symbols", "find_definition", "path"];`
              rust/crates/xtask/src/cli_golden.rs:81 `    &["search", "--json", "impact"],` :94 `    &["knowledge", "search", "--json", "golden capture"],` :105 `    &["wiki", "search", "golden capture"],` :159 `    &["semantic", "--json", "resolve the store path"],` :298 `    &["ask", "--json", "how does resolve_store work"],` :469 `            r#"{"query_kind": "semantic_search"}"#,`
              rust/crates/xtask/src/flow_coverage.rs:216 `                patterns: vec!["federated_search".into()],` (unit-test data)
              rust/crates/cairn-cli/tests/wiki_documents_compat.rs:296 `    for tool in ["wiki_search", "wiki_read"] {` and :299 `    assert!(mcp_tools.contains("26 tools"), "the tool count is stale");` (reads docs/mcp-tools.md)
              whole-word scan at Baseline (this session): 87 files outside the FR-015 exclusions, among them the templates under rust/crates/cairn-cli/templates/agent_integration/, README.md (11), docs/architecture-diagrams.md (28), docs/diagrams/*.svg, docs/flows/flows.json, docs/modules/modules.json, rust/golden/cli/cases.json (13), 21 files under rust/golden/mcp/
              rust/golden/cli/cases.json — corpus output naming `search_symbols` / `knowledge_search` / `semantic_search` in kept cases: 'viz --scope module --module src/cairn/graph --format dot', 'viz --scope impact --symbol resolve_store --depth 2 --format json', 'compass flow build_pack' (and its --dry-run / --as-workflow variants), 'memory list' (seeded memory titles)
              internal identifiers spelled as removed names: rust/crates/cairn-query/src/tools_search.rs:161 `pub fn search_symbols(` :675 `pub fn semantic_search(`; rust/crates/cairn-query/src/tools_km.rs:10 `mod knowledge_search;`; rust/crates/cairn-cli/src/cmds_knowledge/docs.rs:290 `pub(super) fn knowledge_search(`
  status:     NOT_STARTED
  verify:     rg -l -w -e search_symbols -e semantic_search -e federated_search -e ask_compass -e search_knowledge -e wiki_search -e knowledge_search -e recall_memory -e 'cairn semantic' -e 'cairn federated-search' -e 'cairn ask' -e 'cairn knowledge search' -e 'cairn wiki search' -e 'cairn memory search' --hidden -g '!.git' -g '!target/**' .
  gap:        templates, docs, diagrams, registries, goldens, hints and internal identifiers; see D-002 and D-007

item 16: "FR-016 — search benchmark (fixture gate + cairn-repo report)"
  evidence:   rust/crates/xtask/src/flow_bench.rs:1 `//! \`flow-bench\`: story-to-flow benchmark over the conduit-mini fixture (step recall and precision,`
              rust/crates/xtask/src/flow_bench.rs:148 `fn build_store(` (drives `cairn build` over a scratch copy)
              rust/golden/bench/README.md "`conduit-mini/` — a small layered TypeScript API"
              rust/crates/cairn-build/src/builder.rs:146 `pub fn build_graph(`; rust/crates/cairn-build/src/embeddings.rs:487 `pub fn embed_all(` :986 `pub fn embed_knowledge(` :1180 `pub fn embed_memory(`
              rust/crates/xtask/Cargo.toml `cairn-build = { path = "../cairn-build" }` and `cairn-query = { path = "../cairn-query" }`
  status:     NOT_STARTED — no `recall@` metric in rust/crates/xtask/src (intent Code state)
  verify:     rg -n "recall@" rust/crates/xtask/src
  gap:        fixture corpus, frozen fixture store, labelled queries, gate test, `search-bench` command

item 17: "Symbol-pipeline golden coverage (spec Risks; open decision)"
  evidence:   rust/crates/cairn-query/tests/golden_search.rs:16 `    let fixture_path = root.join("rust/golden/mcp/search_symbols.json");` and :56 `    let fixture_path = root.join("rust/golden/mcp/semantic_search.json");`
              rust/golden/search/README.md "`../mcp/semantic_search.json` -- `spike_queries` holds the captured query / response pairs this store must serve golden-equal"
              spike_queries at Baseline: search_symbols.json 6 entries (normalization `"sort_lines": true`), semantic_search.json 3 entries (`"sort_lines": false`); both responses embed removed-tool hints, e.g. tools_search.rs:816 `             wording may not match any token. Try search_symbols(\"...\") for a \`
  status:     PARTIAL — coverage exists but is bound to two files FR-015 deletes and to prose FR-015 rewrites
  verify:     cargo test -p cairn-query --test golden_search
  gap:        D-001

item 18: "NFR-001..NFR-005"
  evidence:   rust/crates/cairn-embed/src/lib.rs:202 `        "hash" | "local" => (EffectiveBackend::Hash, None),` (no network)
              rust/crates/cairn-daemon/src/tools.rs:173 `    if call.tool == "semantic_search" {` (semantic_backend event)
              rust/crates/cairn-daemon/src/server.rs:196 `fn is_empty_tool_result(_tool: &str, text: &str) -> bool {` (prefix list, no "No results for ")
              rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs:327 `        .get("semantic_search")` and :546 `        .and_then(|m| m.get("semantic_search"))`
              rust/crates/cairn-cli/src/cmds_core/dispatch.rs:95 `        CoreCommand::Search(a) => (db_arg(&a.db), "search", a.pattern.clone()),`
              rust/crates/cairn-cli/src/pack.rs:135 `        for m in cairn_query::tools_search::semantic_search(conn, task, head_limit, 0.3, &env) {`
              rust/crates/xtask/src/cli_golden.rs replay: `"case {i}: live {} != frozen {}; re-record the fixtures"` (labels must match in order); `--only LABEL` re-freezes a label prefix
              docs/modules/modules.json rules `"max_prod_lines_per_file": 1500`; rust/crates/cairn-query/src/tools_search.rs is 888 lines
  status:     PARTIAL
  verify:     make gates
  gap:        see Quality table
```

## Architecture

The change adds one query module and rewires the two surfaces onto it.

```text
cairn search (cairn-cli)      MCP search (cairn-daemon)
  clap args -> RawRequest       JSON args -> RawRequest
            \                    /
             cairn_query::search  (new module, query.unified_search)
               request.rs   validate -> SearchRequest | SearchError::Usage
               search.rs    run(): embed once, route cache, layers, fuse
               code.rs      keyword_symbols + dense_symbols (tools_search)
               docs.rs      passage_rankings (tools_documents::search)
                            knowledge keyword/vector (tools_km::knowledge_rank)
               pages.rs     generated pages (wiki/pages/, compass/) keyword
               memory.rs    rank_memories (tools_km::memory_search)
               votes.rs     memory vote list (weight 0.5)
               cache.rs     lookup_cached_answer (tools_flow::path_cache)
               stores.rs    --all-stores walk (tools_federation)
               fuse.rs      weighted RRF, k = 60, id tie-break
               neighbors.rs --include-callers (graph::get_callers/get_callees)
               render.rs    text (Surface::Cli | Surface::Mcp), JSON
```

- **Boundaries.** The core owns ranking, ids, notes and both renderings,
  so CLI and MCP differ only in flag spelling (`Surface`). The CLI owns
  argument parsing, store opening, exit codes and telemetry; the daemon owns
  the catalog entry, argument extraction, connection leasing and telemetry.
- **Data flow of one search.** Validate; resolve the `SemanticEnv` once;
  for `hybrid`/`semantic` embed the query once and hand the same vector to
  every layer; consult the route cache (FR-007 conditions); collect each
  searched layer's keyword and vector lists (pool `max(50, limit)`, code and
  docs vectors cut at `--threshold`); build the memory vote list when the
  scope includes code; fuse all lists by weighted RRF; prepend pinned cache
  hits for scope `all`; truncate to `--limit`; attach neighbors; render.
- **Retained pieces.** The symbol hybrid pipeline stays for `pack` and
  `explore` under the names `hybrid_symbols` / `keyword_symbols`; the
  dashboard keeps calling `search_passages` (A7).

## Solution
### Chosen approach

A new `cairn_query::search` module (D-010) is the single ranking path.

- **Rankings (FR-002, FR-003).** Each layer exposes separate ranked lists
  instead of a fused answer: code (`keyword_symbols` with `kind`, and
  `dense_symbols` from today's `dense_retrieve`), passages
  (`passage_rankings`, the two lists `search_passages` already builds),
  knowledge documents (`lexical_search` and `semantic_knowledge_search`
  exposed as two lists), generated pages (a keyword ranking over
  `wiki/pages/` and `compass/` concepts, the `wiki_page_hits` token rule
  scored by occurrence count, moved into cairn-query), memories
  (`rank_memories`: today's lexical and semantic legs with their fused score
  kept). Every list entry is a prefixed id (`sym:`, `doc:PAGE#N`, `know:`,
  `wiki:`, `mem:`; FR-006). Layer functions take the `SemanticEnv` and the
  pre-embedded query (D-003); the old entry points delegate to them so
  their behavior is unchanged.
- **Modes (FR-002, FR-004).** `keyword` uses only keyword lists and never
  embeds; `semantic` only vector lists; `hybrid` both. If the query cannot
  be embedded (backend unavailable, embed error, or no searched layer holds
  a vector for the active model) `hybrid` keeps the keyword lists and adds
  the ux.md fallback note; `semantic` returns `SearchError::Failed` with the
  ux.md copy. In `semantic` mode a single layer without vectors is named by
  the `LAYER layer unavailable: no vectors for model MODEL.` note, and
  generated pages add their fixed note. With the hash backend, `semantic`
  and `hybrid` add the hash note.
- **Fusion (FR-005, FR-008).** `fuse.rs` generalizes `rrf_fuse` to
  weighted lists: score(id) = Σ weight / (60 + rank). Keyword and vector
  lists weigh 1.0; the memory vote list weighs `MEMORY_VOTE_WEIGHT = 0.5`.
  Order: score descending, then id ascending (byte order). Each hit records
  the names of the lists that contained it (`via`).
- **Memory votes (FR-008, D-004).** Voters: memories ranked by
  `rank_memories` for the query that are tier `tribal`, latest revision,
  not pending, stance not `contested`, with at least one file or symbol
  reference and a refs-verified fraction of exactly 1.0. Vote = the
  memory's match score (its fused score in the memory ranking) × 0.5 when
  `tentative`. A candidate is any code id among the top max(50, limit)
  entries a code keyword or vector list contributes (the same pool as
  FR-002); a memory references a candidate when a symbol ref
  (trailing `()` stripped) equals the candidate's name or qualified name or
  is a `.`-suffix of the qualified name, or a file ref equals the
  candidate's file path or matches it as a path suffix. The vote list ranks
  candidates by summed votes (ties by id); `boosted_by` keeps every voter's
  id, title and stance. Not computed with `--all-stores` or without code in
  scope.
- **Route cache (FR-007, FR-013, D-005).** `path_cache` gains a public
  `lookup_cached_answer` returning the provenance and the located symbol
  rows; search consults it only for `hybrid`/`semantic`, scope `code`/`all`,
  no `--all-stores`, cache on. Scope `code`: the located symbols are the
  hits (`via cache`). Scope `all`: they are pinned first and removed from
  the fused list. `ALL_TOOLS` gains `search`; `record_answer_text` accepts
  `explore` and `search` only.
- **All stores (FR-010, D-011).** `stores.rs` reuses the registry walk and
  store classification of `tools_federation`, runs the code layer of each
  store in the requested mode, and fuses every store's lists together.
  Unsearchable stores become notes and `errors` entries; `No stores are
  registered.` / `No store could be searched.` are `SearchError::Failed`.
- **Neighbors and kind (FR-011).** `neighbors.rs` moves
  `attach_neighbors` into cairn-query; `kind` filters the code keyword list
  and drops vector entries of another kind.
- **Rendering (FR-006, FR-012).** `render.rs` builds the ux.md text and JSON
  from one `SearchResponse`; `Surface::Mcp` swaps flag spellings for
  parameter names (`--no-cache` → `cache=false`, `--all-stores` →
  `all_stores`, `--scope code` → `scope=code`, `--include-callers` →
  `include_callers`, `--as-of` → `as_of`) in notes, errors and the
  `Cached:` line.
- **Surfaces (FR-001, FR-012, FR-014).** The CLI replaces `SearchArgs` and
  its handler and deletes `semantic`, `federated-search`, `ask` and the
  `knowledge|wiki|memory search` subcommands. The daemon adds `search` and
  deletes the eight tools; `request.rs` also parses MCP JSON strictly
  (wrong type or range → error naming the parameter; nothing clamped).
- **Removal and references (FR-014, FR-015, D-002).** Tool renderers,
  `route_query`/`ask_compass`, `recall_memory`/`knowledge_search`/
  `search_knowledge` tool functions and the federated text renderer go once
  no surface calls them. Internal identifiers spelled as removed names are
  renamed. Templates, docs, diagrams, registries, goldens and hints are
  rewritten; a workspace test runs the FR-015 scan.
- **Benchmark (FR-016, NFR-003, D-006).** `rust/golden/bench/search/`
  holds seeded documents, concepts, labelled queries and a frozen fixture
  store; a test in the xtask crate runs the quality gate; `cargo xtask
  search-bench` prints the report, checks the gate and the latency bound,
  and with `--repo PATH` reports over the cairn repo.
- **Golden coverage (D-001).** Before any rename or deletion, the spike
  queries are frozen as a ranking-level oracle that the retained pipeline
  must reproduce; the MCP goldens are deleted only after the oracle is
  green.

### Alternatives rejected
| Alternative | Why rejected |
|---|---|
| Keep `rust/golden/mcp/semantic_search.json` and `search_symbols.json` as the pipeline oracle | FR-015 deletes the removed tools' goldens and their prose embeds removed-tool hints |
| Re-capture the spike goldens from the Rust pipeline | turns a frozen oracle into a self-referential snapshot; the conversion keeps the original bytes as the authority |
| Put the core in `tools_search.rs` | already 888 lines against the 1500-line module cap, and the core imports km, documents, flow and federation |
| Each surface fuses its own layers | CLI and MCP must return the same hits, ids, order and notes (FR-012) |
| Keep `ask`'s intent router for scope `all` | A2 drops it; fusion with ids is deterministic and benchmarkable |
| Exempt internal identifiers in the FR-015 scan | an identifier list in the scan grows with every helper; renaming keeps the scan a plain whole-word search |
| Build the benchmark store inside the test | a full build and embed per test run is slow and depends on process env; a frozen store with an explicit hash `SemanticEnv` is hermetic |
| Memory votes as a post-fusion score bonus | the design fixes memory as one RRF list with a bounded weight (Q-g, Q-h) |

## Interfaces & data
- **Interfaces**:
  - CLI `cairn search QUERY` with `--mode hybrid|semantic|keyword`,
    `--scope code|docs|memory|all`, `--all-stores`, `--limit N` (1–1000,
    default 20), `--threshold F` (0.0–1.0, default 0.3), `--no-cache`,
    `--include-callers`, `--kind KIND`, `--tier TIER`, `--as-of DATE`,
    `--include-superseded`, `--json`, `--db PATH`, `--knowledge PATH`.
    Exit 0 with hits, 1 without (or semantic embed failure, missing store,
    no store searchable), 2 on usage errors. `--refresh`/`--no-refresh`
    are gone (A13).
  - MCP tool `search`: `query` (required string), `mode`, `scope`,
    `all_stores`, `limit`, `threshold`, `cache` (default true),
    `include_callers`, `kind`, `tier`, `as_of`, `include_superseded`, in
    that order. Returns the text rendering in the `{"result": string}`
    envelope; usage and semantic failures are error results.
  - Rust: `cairn_query::search::{Mode, Scope, Surface, RawRequest,
    SearchRequest, SearchError, SearchResponse, SearchHit, Tuning,
    MEMORY_VOTE_WEIGHT, run, run_with, render_text, render_json,
    empty_text}`; `cairn_query::tools_flow::lookup_cached_answer`.
    Renamed: `tools_search::search_symbols` → `keyword_symbols`,
    `semantic_search` → `hybrid_symbols`, `semantic_search_with_vec` →
    `hybrid_symbols_with_vec`; module `tools_km::knowledge_search` →
    `tools_km::knowledge_rank`.
  - Removed: CLI `semantic`, `federated-search`, `ask`, `knowledge search`,
    `wiki search`, `memory search`; MCP `search_symbols`,
    `semantic_search`, `federated_search`, `ask_compass`,
    `search_knowledge`, `wiki_search`, `knowledge_search`,
    `recall_memory`; their Rust renderers and tool functions.
  - xtask: `cargo xtask search-bench [--build-fixture] [--repo PATH]
    [--json FILE]`.
- **Data and migrations**: none. Path memories keep `path_tool:
  semantic_search` and still answer (FR-013); new records write
  `path_tool: search`. Telemetry rows use tool name `search`; events
  `empty_result` carry `query_kind` `search`; `semantic_backend` comes from
  `search` in `hybrid`/`semantic` mode. Old telemetry rows stay; `cairn
  metrics` reads only `search` keys from now on. New frozen data:
  `rust/golden/search/symbol_rankings.json`,
  `rust/golden/bench/search/fixture/`.
- **Compatibility**: a clean break (intent Q-i): removed commands exit 2 as
  unrecognized subcommands, removed tools return `Unknown tool: NAME`; no
  alias, no notice. `install-agents --refresh` rewrites agent templates.
  Re-recorded kept CLI goldens are listed in D-008.

## Quality, threats, and rollback
| Requirement | Design consequence / mitigation | Rollback or verification |
|---|---|---|
| NFR-001 | the query is embedded at most once per search through the configured `SemanticEnv`; keyword mode never embeds; the hash backend computes locally | `cargo test --workspace --no-fail-fast` with `CAIRN_EMBED_BACKEND=hash`; no network client is constructed outside `cairn_embed` |
| NFR-002 | each layer returns its lists or a `LayerUnavailable(reason)` that becomes a note; only `read_or_exit` (missing store) ends the CLI search | layer-failure tests per layer; revert the release commit |
| NFR-003 | one embed per search; pool max(50, limit); generated pages are scanned once per search; `search-bench` times `run` on the fixture queries (≥5 runs after a warm-up, p95, release build) and exits 1 above 50 ms, printing the `hybrid_symbols` p95 and ratio as information | `cargo xtask search-bench` |
| NFR-004 | CLI: `cli_metric_meta` records `search`; MCP: `record_quality_events` emits `semantic_backend` for `search` when the mode is not `keyword` and `empty_result` with `query_kind` `search` when the text starts with `No results for `; `cairn metrics` reads `search` keys | daemon `tool_metrics` tests; `cargo xtask cli-golden` |
| NFR-005 | kept tools and commands are not edited except for hint strings that name removed entry points; MCP goldens of the 18 kept tools are not touched | `cargo xtask parity --store self && cargo xtask cli-golden`; `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings`; `make gates` |
| Threat: untrusted memory bodies | a memory can only re-order candidates already among the top max(50, limit) entries a code keyword or vector list contributes and adds at most 0.5/61 to a score; it never adds a hit | votes unit test asserting no new ids |
| Threat: query text in SQL | code keyword ranking stays on `pattern_to_fts` / parameterized LIKE as today | existing tools_search tests |
| Rollback | revert the release; stores and bundles are compatible both ways (a `path_tool: search` memory is ignored by older lookups) | `git revert` of the merge |

## Code guide
### Golden oracle for the retained symbol pipeline (D-001)
- **Touches**: `rust/crates/cairn-query/tests/golden_search.rs`, `rust/golden/search/README.md`, new `rust/golden/search/symbol_rankings.json`
- **Approach**: convert each spike entry from the two frozen responses once:
  keyword entries keep the pattern, the total count and the shown rows
  (`kind`, `name`, `file`, `line`, `repo`) compared as a sorted set, since
  the source normalization had `"sort_lines": true`; hybrid entries keep the
  query, limit and the ordered matches (`provenance`, `kind`, display name,
  file basename, `repo`, first chunk line) with scores masked as the
  `float` rule did, plus `dense_error: null`. The test calls the engine
  functions directly (`search_symbols` rows at limit 100; `semantic_search`
  with the pinned hash `SemanticEnv`) and compares to the oracle. Land it
  while the MCP goldens still exist: the old and new tests must both pass
  on the same tree.
- **Verify**: `cargo test -p cairn-query --test golden_search`
- **Pitfalls**: the oracle holds corpus symbol names such as
  `search_symbols` (D-007); do not regenerate from Rust output.

### Renames and reusable code rankings (D-002)
- **Touches**: `rust/crates/cairn-query/src/tools_search.rs` and its callers
- **Approach**: rename the pipeline functions; extract `dense_symbols`
  (today's `dense_retrieve`, pool and threshold as parameters) and the
  rerank stage so the core can call them; keep `hybrid_symbols` byte-equal
  in behavior (golden oracle).
- **Verify**: `cargo test -p cairn-query`
- **Pitfalls**: `take_dense_error` is thread-local and cleared on read; the
  core must read it right after its own dense call.

### Layer rankings (D-003)
- **Touches**: `rust/crates/cairn-query/src/tools_km/memory_search.rs`, `rust/crates/cairn-query/src/tools_km/knowledge_rank.rs`, `rust/crates/cairn-query/src/tools_documents/search.rs`
- **Approach**: add env-and-vector-taking variants that return separate
  keyword and vector lists (memory: with fused scores); existing public
  functions delegate with `semantic_env(None)` so `explore`, `pack`,
  `skillgen`, the dashboard and the ingest smoke search are unchanged.
- **Verify**: `cargo test -p cairn-query`
- **Pitfalls**: `search_memory` records memory references when given a
  session; `rank_memories` must not, the caller decides.

### Search core
- **Touches**: `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/`
- **Approach**: as Solution. Keep every file under the 1500-line cap.
  Determinism: lists are iterated in a fixed order (code, docs passages,
  knowledge, pages, memory, votes; keyword before vector) and ties break
  on id.
- **Verify**: `cargo test -p cairn-query search`
- **Pitfalls**: memory ids are bundle-relative (`rel_cid`); the bench and
  tests pass an explicit hash `SemanticEnv` instead of setting process env.

### CLI
- **Touches**: `rust/crates/cairn-cli/src/cmds_core/` (args, new `search.rs`, dispatch, help), `rust/crates/cairn-cli/src/cmds_knowledge/`
- **Approach**: clap `ValueEnum` for mode/scope, a ranged parser for
  `--limit`, a finite-range parser for `--threshold`; every cross-flag rule
  goes through `search::request`. Open the store like `story` does
  (`read_or_exit`, `conn_store_workspace`, `Bundle::new`, writable cache
  only without `CAIRN_READ_ONLY`). No hits: JSON document (if `--json`),
  stderr line, `negative_answer()`.
- **Verify**: `cargo test -p cairn-cli`
- **Pitfalls**: many CLI tests drive `wiki search` / `knowledge search` /
  `memory search` as probes of import behavior, and
  `tests/common/mod.rs` parses the wiki search report; port them to
  `cairn search --scope docs|memory` rather than deleting coverage.

### MCP
- **Touches**: `rust/crates/cairn-daemon/src/tools.rs`, `rust/crates/cairn-daemon/src/server.rs`
- **Approach**: catalog entry with the ux.md description; dispatch uses
  `ctx.conn()` when the cache may be consulted (reuse counts), else
  `read_conn()`; pass `session_id` only for reference recording on memory
  hits when writable. Add `No results for ` to `is_empty_tool_result`.
- **Verify**: `cargo test -p cairn-daemon`
- **Pitfalls**: `ToolCallMetrics` carries no arguments; add a flag for the
  vector-mode `semantic_backend` event.

### Goldens, templates, docs, registries
- **Touches**: `rust/crates/xtask/src/cli_golden.rs`, `rust/golden/cli/cases.json`, `rust/golden/mcp/`, `rust/crates/cairn-cli/templates/`, `README.md`, `docs/`
- **Approach**: delete removed cases from `COMMANDS` and the matching
  entries from `cases.json` in place; add new `search` cases and re-freeze
  only labels starting `search ` plus the D-008 labels with `cargo xtask
  cli-golden --record --only LABEL`. Delete the 21 removed-tool MCP goldens
  (7 tools × self, attrs, yarl). Regenerate `docs/modules/module-map.md`
  and `docs/flows/coverage.md` with their xtask commands after editing the
  registries.
- **Verify**: `cargo xtask parity --store self && cargo xtask cli-golden && make gates`
- **Pitfalls**: replay order is by `seq`/case order; if a kept case diverges
  only because a removed case no longer ran before it, report it instead of
  re-recording silently; `cargo xtask skill-evals` rejects evals whose
  expected calls name a tool missing from `tools.rs`. The xtask tests
  `replay_of_the_cli_goldens_is_golden_equal` and
  `replay_of_the_pinned_self_store_is_golden_equal` replay against
  whatever release artifacts sit in `target/release`; the CLI replay is
  expected to diverge from T010 until T021 lands, so builders of T010–T020
  check their own crates and the session runs both replays after T021.

## Decisions
### D-001: Symbol-pipeline golden coverage survives as a ranking oracle
- **Context**: `golden_search` replays `spike_queries` from
  `rust/golden/mcp/search_symbols.json` and `semantic_search.json`, which
  FR-015 deletes; their responses are prose that embeds removed-tool hints.
- **Decision**: T001 freezes the same spike queries as
  `rust/golden/search/symbol_rankings.json` (ranked rows, not prose), and
  `golden_search` asserts the retained pipeline against it. It lands
  first, passing next to the old test on the unchanged pipeline; the MCP
  goldens are deleted later (T012), after the renames (T002).
- **Consequences**: the pipeline keeps a frozen oracle over
  `rust/golden/stores/self/store.kg`, the store the old MCP goldens'
  `replay_store` pinned (the spike and semantic stores give other
  rankings); rendering of the new `search`
  is covered by new tests, not by this oracle.

### D-002: Internal identifiers spelled as removed names are renamed
- **Context**: FR-015's whole-word scan matches Rust identifiers such as
  `tools_search::search_symbols`, `tools_search::semantic_search`, the
  module `tools_km::knowledge_search` and test names.
- **Decision**: rename to `keyword_symbols`, `hybrid_symbols`,
  `hybrid_symbols_with_vec`, module `knowledge_rank`; delete the CLI and
  tool functions that carried removed names; rename tests and test
  telemetry fixtures that use removed tool names as data.
- **Consequences**: the scan needs no identifier allow-list; the
  `search_symbols_response`-style renderers disappear with their tools.

### D-003: One query embedding, threaded through every layer
- **Context**: passages, knowledge and memory each call
  `semantic_env(None)` and `embed_query` on their own.
- **Decision**: the core resolves one `SemanticEnv`, embeds once, and
  passes both to every layer ranking; existing entry points keep their own
  env resolution.
- **Consequences**: one embed call per search (NFR-003); tests and the
  benchmark pin the hash backend by value.

### D-004: Memory vote scoring
- **Context**: FR-008 says "a vote equal to its match score" without a
  scale; `search_memory` discards its fused scores.
- **Decision**: the match score is the memory's RRF score in the memory
  layer's own keyword/vector fusion (k = 60); only the order of summed
  votes enters the main fusion. `MEMORY_VOTE_WEIGHT = 0.5` lives in
  `search/votes.rs`; `Tuning` (used by `run_with`) lets the benchmark set
  the weight to 0.0 for the off arm; no CLI flag or MCP parameter exposes
  it.
- **Consequences**: the absolute scale of match scores never matters; one
  constant to tune.

### D-005: Legacy `semantic_search` path memories display as `search`
- **Context**: FR-013 keeps old path memories answering; FR-015 removes the
  name from guidance.
- **Decision**: lookup accepts `path_tool` values `story`, `explore`,
  `search` and the legacy `semantic_search`; the provenance shown in
  `Cached:` lines and JSON `cached.tool` maps `semantic_search` to
  `search`. The legacy key appears only in `path_cache.rs`.
- **Consequences**: no data migration; the stored value stays as written.

### D-006: Frozen benchmark fixture store
- **Context**: FR-016 gates inside the workspace tests; building and
  embedding a store in a test is slow and reads process configuration.
- **Decision**: `cargo xtask search-bench --build-fixture` drives the
  `cairn` binary (as `flow-bench` does) with `CAIRN_EMBED_BACKEND=hash` to
  build `rust/golden/bench/search/fixture/` (store plus bundle) from
  conduit-mini and the seeded corpus; the gate test copies it to a temp dir
  and runs both arms with an explicit hash `SemanticEnv`.
- **Consequences**: the fixture is rebuilt only when its sources change;
  the gate is hermetic and fast.

### D-007: FR-015 scan exclusions miss corpus-derived data (deviation)
- **Context**: kept CLI golden cases print frozen-corpus symbols and seeded
  memory titles (`viz` dot/json, `compass flow build_pack` and variants,
  `memory list` in `rust/golden/cli/cases.json`), and the D-001 oracle
  holds the spike query `search_symbols` and its corpus hit. FR-015's
  first wording exempted only CLI golden case arguments, not their output,
  and not `rust/golden/search/`.
- **Decision**: treat these as indexed data in the spirit of the
  `rust/golden/stores/` exclusion; the scan test (T026) applies FR-015's
  exclusions as written: it skips `rust/golden/search/` and binary files,
  and in `rust/golden/cli/cases.json` it skips the label, arguments and
  output of kept cases this change does not record or re-record where the
  name appears only as a frozen-corpus symbol or seeded memory title,
  while checking every case this change records or re-records in full.
- **Consequences**: FR-015 now carries these exclusions; T026 scans
  exactly the FR-015 exclusion list.

### D-008: Kept CLI goldens that must be re-recorded (deviation)
- **Context**: NFR-005 says kept CLI commands replay unchanged, but their
  output lists removed subcommands or the telemetry key.
- **Decision**: re-freeze exactly these labels with `--record --only`:
  `--help`, `search --help`, `knowledge --help`, `memory --help`,
  `wiki --help`, `metrics`, `metrics --quality`; every other kept case
  must replay unchanged.
- **Consequences**: NFR-005 names these seven as its exceptions; T021
  re-freezes these seven plus the new `search` cases and nothing else.

### D-009: MCP tool count
- **Context**: 26 tools at Baseline (`EXPECTED_TOOLS: [&str; 26]`).
- **Decision**: 26 − 8 + `search` = 19, the FR-014 list; every count
  statement says 19.
- **Consequences**: `daemon_tools.rs` asserts the 19-name catalog in order.

### D-010: The core is a new module `cairn_query::search`
- **Context**: module-map enforces per-module import edges and a
  1500-line file cap.
- **Decision**: new module id `query.unified_search` (paths
  `rust/crates/cairn-query/src/search.rs` and
  `rust/crates/cairn-query/src/search/*.rs`), allowed to import
  `query.search`, `query.km`, `query.documents`, `query.flow`,
  `query.federation`, `query.graph`, `query.util`, `store.*`.
- **Consequences**: T025 registers it; `query.federation` and `query.km`
  lose their removed surfaces.

### D-011: `--all-stores` ids and ties
- **Context**: FR-006 ids are `sym:` plus the symbol id; ids can repeat
  across stores.
- **Decision**: the fusion key is the store key plus the symbol id; the
  shown id stays `sym:ID`; ties break by shown id, then workspace path.
- **Consequences**: a symbol present in two stores appears twice, each
  naming its workspace.
