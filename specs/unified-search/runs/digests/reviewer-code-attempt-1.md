tools: Read, Grep, Glob, SubagentHandback
digest: lens code · BLOCK 0 · WARN 2 · NIT 2
F-code-01 · WARN · rust/crates/cairn-query/src/search.rs:309 · CODE-01 · With `--scope code --kind KIND` and a route-cache hit the cached symbols are returned without any kind filter, so a search asking for one symbol kind can list hits of another kind, against FR-011.
F-code-02 · WARN · rust/crates/cairn-query/src/search.rs:275 · CODE-03 · `--all-stores` now reads the registry through a loader that turns an unparseable `workspaces.json` into an empty map, so a corrupt registry is reported as `No stores are registered.` where Baseline named the unreadable file, and the test guarding that was deleted instead of ported.
F-code-03 · NIT · rust/crates/cairn-query/src/search.rs:320 · CODE-01 · The scope-code cache-answer branch returns an empty notes list, so a hybrid or semantic answer under the hash embedder reports backend `hash` without the hash note FR-004 requires.
F-code-04 · NIT · rust/crates/cairn-cli/tests/review_core_reads.rs:783 · CODE-09 · `shared_embed_is_not_a_flag` still drives the removed `federated-search` subcommand, so its exit-2 assertion passes whether or not `--shared-embed` is a flag and the test proves nothing.

## Evidence

### F-code-01
Contract, `specs/unified-search/spec.md` FR-011: "`--kind KIND` shall keep only code hits of that symbol kind".

`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:306-312`:
```
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits = cache::hits(conn, &answer, request.limit)
            .into_iter()
            .map(|hit| with_neighbors(conn, request, hit))
            .collect();
```
`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/cache.rs:30-34` — the consult condition never reads `request.kind`:
```
    let consulted = request.cache
        && request.mode.uses_vectors()
        && !request.all_stores
        && matches!(request.scope, Scope::Code | Scope::All)
        && bundle.root.is_dir();
```
`cache.rs:48-52` — `hits` takes only the limit and maps every cached row (`kind: row.kind.clone()`), no filter:
```
pub(super) fn hits(conn: &Connection, answer: &CachedAnswer, limit: usize) -> Vec<SearchHit> {
    answer
        .symbols
        .iter()
        .take(limit)
```
Trigger: an accepted path whose symbols are functions matches the query at 0.8 or above; `cairn search "QUERY" --scope code --kind class` (hybrid, cache on by default) returns those functions `via cache`. The same branch does honor the other half of FR-011 (`with_neighbors` for `--include-callers`), so only `kind` is dropped. The owner test `kind_keeps_only_code_hits_of_that_kind` (`rust/crates/cairn-cli/tests/search_cli.rs:619`) has no accepted path, so it does not reach this branch.

Why WARN and not BLOCK: FR-007 also says "On a hit with scope `code` the cached symbols are the answer", and tech.md's design text ("`kind` filters the code keyword list and drops vector entries of another kind") is silent on the cache. The contract does not state which clause wins, so this is an edge-case gap between two FRs, not an unambiguous violation.

### F-code-02
`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:274-276`:
```
pub fn run_all_stores(request: &SearchRequest) -> Result<SearchResponse, SearchError> {
    stores::search(request, &env_for(request.mode), registered_stores())
}
```
`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_federation.rs:29`: `cairn_store::paths::load_registry()`

`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-store/src/paths.rs:115-117`:
```
/// `try_load_registry` with an absent or unparseable registry read as empty.
...
    try_load_registry().unwrap_or_default()
```
Baseline guard, removed by this diff (`specs/unified-search/runs/review/diff.patch:4105-4107` and `:4218-4221`):
```
-    if let Some(message) = unreadable_registry() {
-        return command_error(&message);
-    }
...
-fn unreadable_registry() -> Option<String> {
-    store_paths::try_load_registry().err()
-}
```
Guard test deleted, not ported (`diff.patch:6526-6537`):
```
-fn federated_search_names_an_unreadable_registry() {
-    std::fs::write(fx.home.join("workspaces.json"), "{ truncated").expect("registry");
-    ...
-        run.stderr.contains("not a parseable workspace registry"),
-        "a corrupt registry reads as an empty one: {}",
```
Trigger: `workspaces.json` holds `{ truncated`; `cairn search one --scope code --all-stores` exits 1 with `Error: No stores are registered.`. FR-010 reserves that message for "When no store is registered". A grep of `rust/crates` finds `not a parseable workspace registry` only in `cairn-store/src/paths.rs`, so no remaining test covers the search path. `rust/crates/cairn-cli/tests/search_stores.rs:241` (`no_registered_or_searchable_store_exits_one`) covers only the truly empty registry and corrupt store databases.

### F-code-03
Contract, spec.md FR-004: "WHERE the active backend is the hash embedder, `semantic` and `hybrid` results shall carry a note naming the hash backend and saying its vectors reflect token overlap only."

`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:313-322` (cache-answer return):
```
        return Ok(SearchResponse {
            ...
            backend,
            cached: Some(answer.provenance),
            hits,
            notes: Vec::new(),
            stores: None,
        });
```
The note is added only on the non-cached path, `search.rs:393-395`:
```
    if backend.is_some() && env.backend == EffectiveBackend::Hash {
        notes.push(HASH_NOTE.to_string());
    }
```
Trigger: hash backend, an accepted path matches, `cairn search "QUERY" --scope code --json` gives `"backend": "hash"` with `"notes": []`. Scope `all` with a pinned cache hit continues to line 393 and does carry the note.

### F-code-04
`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-cli/tests/review_core_reads.rs:777-786`:
```
fn shared_embed_is_not_a_flag() {
    let fx = Fixture::new("no-shared-embed");
    let run = cli(
        &fx.home,
        Some(&fx.ws),
        &[],
        &["federated-search", "one", "--shared-embed"],
    );
    assert_eq!(run.code, Some(2), "{}{}", run.stdout, run.stderr);
}
```
spec.md FR-014: "`cairn federated-search` ... shall no longer exist (each exits 2 as an unrecognized subcommand)". Exit 2 now comes from the unknown subcommand, before any flag is parsed, so the assertion holds for any trailing argument. Unknown flags on the surviving command are already covered by `only_the_listed_options_are_accepted` (`rust/crates/cairn-cli/tests/search_cli.rs:295`).

## Builder notes judged (no finding unless listed above)
- **T011, `str_of` deleted from `cmds_core/shared.rs`**: clean. No caller remains in cairn-cli; the only other `str_of` is the unrelated helper in `cairn-query/src/tools_km/concept.rs`.
- **T015, `federated_search_data` and `FederatedResult` deleted**: clean as a removal. No reference remains under `rust/crates`. The one thing lost with the old CLI handler is the unreadable-registry guard, filed as F-code-02.
- **T008, removed `all_stores` assertion**: acceptable. `run_with` with `all_stores` reads the real registry (`search.rs:295-297`), so an in-crate assertion would not be hermetic. The behavior is still proven at the CLI boundary by `memory_votes_apply_only_to_code_on_one_store` (`rust/crates/cairn-cli/tests/search_memory.rs:558-564`), which asserts `boosted_by == []` for every `--all-stores` hit.
- **`shared_embed_is_not_a_flag`**: filed as F-code-04.

## Considered, not filed
- **Notes are not printed when a text search has no hits** (`rust/crates/cairn-query/src/search/render.rs:14-16`, `rust/crates/cairn-cli/src/cmds_core/search.rs:81-84`). A degraded hybrid search or a missing bundle that also finds nothing shows only `No results for 'QUERY'.`, over MCP too. ux.md's States table pins that exact Empty output and leaves Empty as "—" for the Hybrid degraded and Layer unavailable rows, and `no_hit_search_says_so_and_exits_one_in_text_and_json` asserts stderr is exactly that line. So this is contract-pinned behavior and a contract gap for the spec owner, not a code defect.
- **Empty-string `kind`, `tier`, `as_of` read as absent** (`rust/crates/cairn-query/src/search/request.rs:183-185`): judged too minor to file.

## Coverage
- **Read in full**: the four contract docs; all of `rust/crates/cairn-query/src/search.rs` and `search/*.rs`; `rust/crates/cairn-cli/src/cmds_core/search.rs`; the cairn-cli, cairn-query and cairn-daemon `src` hunks of the diff (args, dispatch, removals, metrics, help, the MCP `search` tool and telemetry, `tools_km`, `tools_search`, `tools_flow`); `xtask/src/search_bench.rs`, `search_bench/latency.rs` and `search_bench/metrics.rs`; the test diffs for `common/mod.rs`, `dashboard_parity.rs`, `review_core_b.rs`, `review_core_reads.rs`, `review_knowledge_cli.rs`, `review_knowledge_memory.rs` and `wiki_documents_compat.rs`.
- **Spot-checked only**: `search_cache.rs`, `search_cli.rs`, `search_memory.rs`, `search_stores.rs` and `search_removal.rs` under `rust/crates/cairn-cli/tests/` (the tests relevant to the findings and builder notes, not every body).
- **Not read**: `search_ranking.rs`, `search_surfaces.rs`, the remaining `wiki_documents_*` test ports, the daemon tests (`search_mcp.rs`, `daemon_tools.rs`, `tool_metrics.rs`, `wiki_documents_mcp.rs`), `golden_search.rs`, `km_golden.rs`, `federation_walk.rs`, the xtask `cli_golden`, `flow_bench`, `flow_coverage` and `parity` hunks, `search_bench/corpus.rs` and `fixture.rs`, `xtask/tests/search_bench.rs`, and all docs, diagrams, JSON goldens and the benchmark fixture data. I make no claim about those.
- No tests or linters were run. No prompt-injection attempt was seen in the artifacts read.
