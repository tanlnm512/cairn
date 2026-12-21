tools: Read, Grep, Glob, SubagentHandback
digest: lens code · BLOCK 0 · WARN 0 · NIT 1
F-code-01 · NIT · rust/crates/cairn-query/src/search.rs:318 · CODE-06 · When `--kind` matches no cached symbol the search falls through to ordinary ranking, but the lookup has already written a `path cache hit` row, so the path's `reused` count, its ranking bonus and its decay freshness rise for a search the cache did not answer.

## Evidence

### F-code-01
The lookup runs before the kind check, and the fall-through discards the answer without undoing the write.

`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:316-325`:
```
    let consult_cache = || cache::consult(conn, bundle, request, route);
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits: Vec<SearchHit> = cache::hits(conn, &answer, kind, request.limit)
        ...
        let no_cached_symbol_of_kind = kind.is_some() && hits.is_empty();
        if !no_cached_symbol_of_kind {
```
`/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_flow/path_cache.rs:485-487` — the write happens inside the lookup, on every writable match:
```
        if how.writable {
            tools_km::record_internal_reference(conn, &found.memory, "path cache hit", REF_SESSION);
        }
```
`path_cache.rs:313-321` — the count is the number of those rows:
```
fn reuses(conn: &Connection, memory: &str, carried: i64) -> i64 {
    ...
            "SELECT COUNT(*) FROM memory_refs WHERE memory_path = ?1",
```
`path_cache.rs:460-461` — the count feeds the rank among competing accepted paths:
```
            let bonus = (CONFIRM_BONUS * (confirmations - 1) as f64 + REUSE_BONUS * reuses as f64)
                .min(BONUS_CAP);
```
`/Users/lnmtan/Projects/others/cairn/docs/cli-reference.md:210-211`: "Each hit adds a `memory_refs` row (reuse, and freshness for `cairn memory decay`)."

Trigger: an accepted path for `ledger` holds only functions. `cairn search ledger --scope code --kind class` (hybrid, cache on, not `CAIRN_READ_ONLY`) answers with `"cached": null`, yet each run adds one row. The next plain `cairn search ledger --scope code --json` then shows `cached.reused` higher by one per such run.

The existing contract for the counter is one step per cache answer: `rust/crates/cairn-cli/tests/search_cache.rs:223-225` asserts `second.reused == first.reused + 1`. No test covers the kind-miss case: `search.rs:953-956` and `rust/crates/cairn-cli/tests/search_cli.rs:669-671` assert only hits and `cached`.

Why NIT and not WARN: the amended FR-011 speaks of ranking ("the search ranks as it would without a cache hit"), and the ranking is correct. The side effect is bounded: `REUSE_BONUS` is 0.01 per row under a 0.15 cap, it orders only paths that both match at 0.8 or above, and it needs a writable store.

## Round-1 findings verified

- **Round-1 finding code-01 (FR-011, amended): fixed.**
  - `rust/crates/cairn-query/src/search/cache.rs:58` filters cached rows with `kind.is_none_or(|wanted| row.kind == wanted)` before `take(limit)`. This is the same exact-match rule the keyword list (`s.kind = ?`) and the vector list (`search/code.rs:77`) use.
  - `search.rs:324-337` returns the cached answer only when a symbol of that kind remains. Otherwise it falls through with `cached: None`, and no second lookup runs because `pinned_answer` is scope `all` only (`search.rs:363-367`).
  - Both tests would fail on the round-1 code: `a_kind_filter_narrows_a_cached_answer_or_leaves_the_cache_out` (`search.rs:915`) and `kind_keeps_only_code_hits_of_that_kind` (`search_cli.rs:619`, which asserts the `--kind class` document equals the `--no-cache` one).
  - One side effect remains; it is this round's single NIT, listed at the top.
- **Round-1 finding code-02 (FR-010, amended): fixed.**
  - `search.rs:282` reads `try_registered_stores().map_err(SearchError::Failed)?`, and `rust/crates/cairn-query/src/tools_federation.rs:29` calls `try_load_registry()?`.
  - The message comes from `rust/crates/cairn-store/src/paths.rs:108-111` and matches the FR-010 copy. `run_with` and `run_all_stores` share the path, so CLI and MCP give the same error.
  - The guard is restored at the CLI boundary in `rust/crates/cairn-cli/tests/search_stores.rs:258-272`, which asserts exit 1, the stderr prefix and suffix, and empty stdout. It fails on the round-1 code, which printed `No stores are registered.`.
- **Round-1 finding code-03 (FR-004): fixed.** `search.rs:313-314` computes `hash_note` once and `search.rs:333` puts it on the cached answer. The non-cached path keeps its note order (`search.rs:407-408`). `an_accepted_path_answers_code_and_is_pinned_once_over_every_layer` asserts `first.notes == [HASH_NOTE]` (`search.rs:873`).
- **Round-1 finding code-04: fixed.** `shared_embed_is_not_a_flag` is deleted (`specs/unified-search/runs/review/diff.patch:6570-6580`), and a grep of `rust/crates/**/tests/**` finds no remaining reference. Unknown flags on the surviving command stay covered by `only_the_listed_options_are_accepted` (`search_cli.rs:295`).

## This round's other changes: clean

- **JSON `backend` is the configured name.**
  - `search.rs:312` and `search/stores.rs:53` use `request.mode.uses_vectors().then(backend_name)`, which matches ux.md ("the configured backend name, `null` in keyword mode").
  - The hash note still keys on the effective backend (`env.backend == EffectiveBackend::Hash`), so FR-004 holds when `local` resolves to hash.
  - Notes and errors still name the effective embedder through `backend_label` (`search.rs:465-471`).
  - Unit tests pin the behaviour under `CAIRN_EMBED_BACKEND=local` (`search.rs:811`, `:1231`).
- **Smoke file.** `.github/smoke/cli-commands.txt:3` is now `cairn search URL* --mode keyword --scope code --kind class --json`. Every flag is in FR-001, and `rust/crates/xtask/src/cli_smoke.rs` passes the line unglobbed with `CAIRN_DB` pinned.
- **CHANGELOG.** The entry matches the contract on flags, exit codes, the three `--all-stores` errors and the removed names.
- **Bench header.** `embedder_label` (`rust/crates/xtask/src/search_bench.rs:136-144`) names hash or native from the env actually run and falls back to the configured name for a server. `rust/crates/xtask/tests/search_bench.rs:52` asserts `embedder hash`.

## Considered, not filed

- **Two tests per restored contract.** The registry error has a CLI test and the unit test `all_stores_names_a_registry_it_cannot_parse` (`search.rs:1287`); the kind-over-cache rule likewise has both. They overlap but each is valid, and the unit test sets `CAIRN_HOME` under `EMBED_ENV_LOCK`, the pattern `tools_km/tests.rs:832-845` already uses. No rubric rule is broken.
- **`embedder_label` mirrors the private `backend_label`.** It is a five-line match in another crate, which CODE-08 puts out of scope.
- **`cargo xtask search-bench --repo` still uses the lax `registered_stores()`** (`search_bench.rs:321`). A corrupt registry there reads as "not a registered workspace". It is a developer-only report path that FR-016 does not cover.

## Coverage

- **Read in full:** the payload, protocol, rubric, `spec.md`, `tech.md` and `ux.md`; `search.rs`, `search/cache.rs`, `search/stores.rs`, `search/code.rs`, `search/render.rs` and `tools_federation.rs` in `rust/crates/cairn-query/src`; `rust/crates/cairn-cli/src/cmds_core/search.rs`; `search_cli.rs` and `search_stores.rs` under `rust/crates/cairn-cli/tests/`; `search_bench.rs` and `search_bench/latency.rs` under `rust/crates/xtask/src/`; `rust/crates/xtask/tests/search_bench.rs`; `rust/crates/xtask/src/cli_smoke.rs`; the diff hunks for the smoke file, CHANGELOG, `tools_federation.rs`, `review_core_reads.rs` and the comment-style baseline.
- **Read in part:** `tools_flow/path_cache.rs` (lookup, reuse and record paths), `cairn-store/src/paths.rs` (home and registry), `rust/crates/cairn-cli/tests/search_cache.rs` (lines 100-455), the daemon's `search_text`, and `docs/cli-reference.md` (search and route-cache sections).
- **Not re-read this round:** the remaining test files, docs, diagrams, goldens and fixture data covered or excluded in round 1. I make no new claim about them.
- The diff file matches the working tree for the files above (spot-checked by symbol at `diff.patch:25266`, `:26229`, `:29290`). No tests or linters were run. No prompt-injection attempt was seen in the artifacts read.
