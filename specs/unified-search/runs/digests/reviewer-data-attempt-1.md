tools: Read, Grep, Glob, SubagentHandback
digest: lens data · BLOCK 0 · WARN 1 · NIT 0
F-data-01 · WARN · rust/crates/cairn-query/src/tools_flow/path_cache.rs:581 · DATA-02 · Recording a `search` path now matches a stored legacy `semantic_search` path through `shown_tool` and marks it superseded, so after a rollback the older binary, which ignores `path_tool: search`, can no longer read either path, and that accepted answer with its confirmations and reuses drops out of the route cache, which contradicts tech.md's claim that stores are "compatible both ways".

## Evidence

### F-data-01
`rust/crates/cairn-query/src/tools_flow/path_cache.rs:578-587`: a new path picks its predecessor by the tool's display name, so a legacy record qualifies:
```
    let previous = current_paths(bundle)
        .into_iter()
        .filter(|c| {
            c.ext_str("path_tool").map(shown_tool) == Some(path.tool)
                && c.ext_str("path_entry") == Some(path.entry)
        })
```
`path_cache.rs:165-171`:
```
fn shown_tool(stored: &str) -> &str {
    if stored == LEGACY_SEARCH_TOOL {
        SEARCH_TOOL
```
`path_cache.rs:619` and `:648-650`: the new memory is written as `search`, and the legacy one is superseded:
```
        ("path_tool".to_string(), ys(path.tool)),
...
    if let Some(old) = &superseded {
        tools_km::mark_superseded(bundle, old, &memory)?;
```
`rust/crates/cairn-query/src/tools_km/memory_capture.rs:122-128` (`mark_superseded`) rewrites the old memory file:
```
    set_ext(&mut old.extensions, "memory_is_latest", Yaml::Boolean(false));
    set_ext(&mut old.extensions, "memory_superseded_by", ys(new_id));
    bundle.write_concept(&mut old)
```
`current_paths` keeps only `memory_is_current` concepts, and `memory_search.rs:54` requires `concept.ext_bool("memory_is_latest").unwrap_or(true)`. The superseded legacy path is therefore no longer current. The baseline lookup filters on `const ALL_TOOLS: [&str; 3] = ["story", "explore", "semantic_search"];` (removed line in the diff), so it never matches the new `path_tool: search` memory either.

Contract it breaks, tech.md, Quality/Rollback row: "revert the release; stores and bundles are compatible both ways (a `path_tool: search` memory is ignored by older lookups)". D-005 also says "no data migration; the stored value stays as written". The rows at risk are every legacy `semantic_search` path memory that a `record_memory type=path tool=search` call re-confirms for a matching intent and entry. After a revert, that accepted answer stops answering, along with its carried `path_confirmations` and `path_reuses`. No test covers recording over a legacy path: tests.md only checks lookup of a legacy path and rejection of `tool=semantic_search`.

Checked and clean:
- Every read path in `cairn_query::search` (`search.rs`, `search/*.rs`) is write-free; it has no INSERT/UPDATE/DELETE/execute/write_concept.
- `--all-stores` opens each store with `cairn_store::conn::open_read_only`, checks `symbols` with `table_error`, and turns any schema or open failure into an `errors` entry.
- The CLI search uses `read_or_exit` (a missing store is an error, never created), and `record_cli_metric` returns early when `!db_path.is_file()`.
- MCP `search_text` records `memory_refs` only when there is a session and the daemon is not read-only. It records only tribal hits under the bundle-relative `mem:` id, the same key `search_memory` used, through the transactional `record_references_batch`.
- `RouteCache.writable` follows `CAIRN_READ_ONLY` on the CLI and `!ctx.read_only` on MCP.
- `cairn metrics` reads only `tool_name='search' AND source='mcp' AND status='ok'` rows, with empties bounded by the oldest retained row.
- The benchmark opens its frozen fixture and the `--repo` store read-only, with no route cache.
- The change has no schema migration.
- CLI `cairn search` no longer writes `memory_refs` (the removed `cairn memory search` passed `Some("cli")`). This is documented in docs/architecture-diagrams.md ("An MCP `search` whose scope includes memory writes a `memory_refs` row…"), so it is not filed.
