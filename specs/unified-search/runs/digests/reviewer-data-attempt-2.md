tools: Read, Grep, Glob, SubagentHandback
digest: lens data · BLOCK 0 · WARN 1 · NIT 0
F-data-01 · WARN · rust/crates/cairn-query/src/search.rs:318 · DATA-06 · A writable code-scope search with `--kind` runs the route-cache lookup before the kind filter, and that lookup stores a `memory_refs` "path cache hit" row, so a search whose cached answer has no symbol of the requested kind and falls through to a fresh ranking still adds a reuse to the accepted path, which inflates its displayed `reused Nx` count and the REUSE_BONUS it gets in later lookups.

## Evidence

### F-data-01
The lookup is consulted first and the kind filter runs after it. `rust/crates/cairn-query/src/search.rs:316-337`:
```
    let consult_cache = || cache::consult(conn, bundle, request, route);
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits: Vec<SearchHit> = cache::hits(conn, &answer, kind, request.limit)
...
        let no_cached_symbol_of_kind = kind.is_some() && hits.is_empty();
        if !no_cached_symbol_of_kind {
            return Ok(SearchResponse {
```
When `no_cached_symbol_of_kind` is true, control falls through to the full search. `pinned_answer` is consulted only for `Scope::All` (`:363-367`), and `--kind` is accepted only with scope `code` (`request.rs:465`). The cached answer is therefore thrown away, but the side effect below has already run.

`cache::consult` passes `route.writable` to `lookup_cached_answer` (`search/cache.rs:38-44`). That call reaches `best`, which writes the reuse before returning the hit. `rust/crates/cairn-query/src/tools_flow/path_cache.rs:485-487`:
```
        if how.writable {
            tools_km::record_internal_reference(conn, &found.memory, "path cache hit", REF_SESSION);
        }
```
`memory_search.rs:141-143` turns that into a committed row: `INSERT INTO memory_refs (id, memory_path, session_id, referenced_at, context) VALUES (?, ?, ?, ?, ?)`. Later lookups count those rows as reuses (`path_cache.rs:313-321`, `SELECT COUNT(*) FROM memory_refs WHERE memory_path = ?1`) and add them to the path's rank (`:459-461`, `REUSE_BONUS * reuses as f64`).

Rows at risk: one false `memory_refs` row for that path memory per CLI or MCP search over code with `--kind` whose accepted path has no symbol of that kind. Each row raises the path's shown reuse count and its rank bonus, although the path never answered.

Contract: spec.md FR-011 says "when no cached symbol has that kind the search ranks as it would without a cache hit". tests.md applies the "leave the reuse count as it was" rule to searches the cache does not answer (TC lines 159 and 164). The owner test `kind_keeps_only_code_hits_of_that_kind` (`rust/crates/cairn-cli/tests/search_cli.rs:669-671`) checks only that the hits equal the `--no-cache` run. The unit test `a_kind_filter_narrows_a_cached_answer_or_leaves_the_cache_out` (`search.rs:953-956`) checks only `method.cached.is_none()`. Neither checks the reuse count after a fall-through.

Checked and clean:
- `try_registered_stores` (`rust/crates/cairn-query/src/tools_federation.rs:25-42`) only calls `cairn_store::paths::try_load_registry` (`rust/crates/cairn-store/src/paths.rs:89-113`), which uses `read_to_string` and a parse. It has no lock, no write and no rename, and it returns Err naming the file instead of an empty map that a writer could save over the registry. The lax `registered_stores()` is used only by the read-only benchmark (`search_bench.rs:321`). None of the registry writers (`store_paths.rs` `save_registry` / `update_registry`) is on this path.
- `lookup_cached_answer` (`path_cache.rs:755-775`) now returns structured symbols, de-duplicated by id. It writes nothing beyond the existing writable-gated reuse and expiry.
- The round-1 F-data-01 (`record` superseding a legacy `semantic_search` path, `path_cache.rs:578-587`) is unchanged this round. The validator accepted it, so it is not re-filed.
- No schema migration is in the diff.
