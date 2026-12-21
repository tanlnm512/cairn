tools: Read, Grep, Glob
digest: lens performance · BLOCK 0 · WARN 1 · NIT 0
F-performance-01 · WARN · rust/crates/cairn-query/src/search/votes.rs:142 · PERF-01 · Memory votes run `rank_memories` again on every code or all-scope search, and its keyword pass reads and parses every non-document concept file in the bundle, then reads every memory file again when two or fewer tribal hits survive, so each MCP `search` does one to two extra full-bundle disk scans that grow with bundle size and repeat the scan `memory::gather` already did in scope `all`.

## Evidence

### F-performance-01
The vote pass runs on every search whose scope includes code and that has a bundle. The default request is `--scope all --mode hybrid` (request.rs test `defaults_are_hybrid_all_twenty_and_point_three`). From `rust/crates/cairn-query/src/search.rs:397-400`:
```
let memories_vote =
    tuning.memory_vote_weight > 0.0 && request.scope.includes(Layer::Code) && bundle_ok;
let ballots = if memories_vote {
    votes::tally(&ctx, &gathered.items)
```
`votes::voters` (`rust/crates/cairn-query/src/search/votes.rs:137-150`) ranks memories again, this time with a tribal filter:
```
let filter = MemoryFilter {
    tier: Some(VOTING_TIER),
    ...
let Ok(rankings) = rank_memories(
    ctx.conn,
    ctx.bundle,
    &ctx.request.query,
    ...
    ctx.pool,
```
In scope `all`, `rust/crates/cairn-query/src/search/memory.rs:23-30` has already run the same function over the same bundle for the memory layer (`let rankings = match rank_memories(`).

Every call to `rank_memories` does whole-bundle file I/O. From `rust/crates/cairn-query/src/tools_km/memory_search.rs:273-285`:
```
let mut hits: Vec<Concept> = bundle
    .search(query, Some(limit))?
    ...
if hits.len() <= 2 {
    let all_mem: Vec<Concept> = bundle
        .list_concepts(Some("memory/"))
        .into_iter()
        .filter_map(|cid| bundle.read_concept(&cid).ok())
```
`Bundle::search` passes no prefix, so it reads every concept except pending drafts and document pages. That includes knowledge docs, wiki pages, compass guides and memories. It then applies the limit only after scoring all of them. From `rust/crates/cairn-query/src/tools_km/bundle.rs:155-186`:
```
for cid in self.list_concepts(prefix) {
    ...
    let concept = match self.read_concept(&cid) {
    ...
results.truncate(limit.unwrap_or(usize::MAX));
```
The tribal filter is applied after that top-`pool` cut over the whole bundle, so two or fewer surviving tribal hits is the common case. That triggers the second read of every memory file.

The growing input is the number of concept files in `.knowledge/` (knowledge, wiki pages, compass and memories). The hot caller is the daemon's MCP `search`, which calls this once per tool call (`rust/crates/cairn-daemon/src/tools.rs:1030`: `unified::run(&conn, &ctx.bundle(), &request, Some(route))`).

Scope `code` used to do no bundle scan for ranking. It now does one or two scans per query for voting alone. Scope `all` does the memory scans twice. The NFR-003 bound (spec.md:362-368) times only the committed fixture, which has about 20 memories. The measured 10.1 ms p95 therefore does not show this cost, which grows linearly with bundle size.

Checked and not flagged:
- `--include-callers` (neighbors.rs): two queries per code hit, each with `LIMIT 5`, on the indexed `edges(source_id)` and `edges(target_id)`; the hit count is capped by `MAX_LIMIT`.
- `--all-stores` (stores.rs): one read-only open and one code gather per registered store, as the contract requires.
- Route cache: consulted at most once per search.
- Vote tally: candidates × voters is bounded by the pool.
- Metrics aggregation (metrics.rs `search_outcomes`): cold CLI and dashboard path on indexed `tool_metrics` and `events` columns.
- Per-query reads of document passages and generated pages are carried over from the existing document and knowledge search; this diff did not introduce them.

Files: /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/votes.rs, /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs, /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/memory.rs, /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_km/memory_search.rs, /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_km/bundle.rs
