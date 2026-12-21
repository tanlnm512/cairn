tools: Read, Grep, Glob, SubagentHandback
digest: verdict APPROVE · gates 4/4 green · blocks 0 · deviations 11 · reasons all four user rulings are implemented and match the relocked contract (kind filter on a cache answer, configured-name backend, named registry error, smoke line and CHANGELOG entry); the attempt-2 data WARN and code NIT (a kind-miss search still writes one path cache hit row) breach no FR or TC and are acceptable to deliver with as a named follow-up; all 11 deviations stay accepted; F-performance-01, F-ux-01 and round-1 F-data-01 carry forward unchanged; commit-gate condition is that docs/ingest-query-model.md and docs/team-server-architecture.md stay out of the commit per the user ruling

## Verdict in one paragraph

APPROVE. Every escalated point from pass 1 now has a user ruling, and fix round 3 implements each one in the tree. The gate table is four PASS rows with nothing SKIPPED or RULED, and no BLOCK was filed in either attempt. The one new defect is real but small and outside the contract's letter, so I rule it deliverable with a follow-up. It does not need rework.

Deviation count: 11 typed rows in this payload. The 5 untyped builder choices I counted in pass 1 were not handed to me this time; my acceptance of them stands.

## The kind-miss reuse row (attempt 2 F-data-01 WARN, F-code-01 NIT): acceptable to deliver with

The defect is confirmed in the tree:
- `/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:316-325` consults the cache before the kind check, then falls through when `no_cached_symbol_of_kind` is true.
- `/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_flow/path_cache.rs:485-487` has already written the row: `if how.writable { tools_km::record_internal_reference(conn, &found.memory, "path cache hit", REF_SESSION); }`.

Why it does not gate delivery:
- **No clause is breached.** Amended FR-011 says "when no cached symbol has that kind the search ranks as it would without a cache hit". The ranking is correct, and TC-045's owner test asserts `with_cache == afresh` (`search_cli.rs:669-671`).
- **The "leave the reuse count as it was" rule does not reach this case.** tests.md applies it to TC-028 (`--no-cache`) and TC-029 (searches that never consult the cache). A hybrid `--scope code --kind` search does consult the cache under FR-007.
- **The write is in a class ux.md already declares**: "search writes no user data (only telemetry and route-cache reuse counts, as today)".
- **The effect is bounded.** `REUSE_BONUS` is 0.01 under `BONUS_CAP` 0.15 (`path_cache.rs:22-23`), and it only orders accepted paths that both match at 0.8 or above. It needs a writable store (`cmds_core/search.rs:57`). Nothing is lost or made unreadable.
- **The path match itself was real.** The path matched at 0.8 or above and every symbol resolved. Only the "it answered" part of the count is untrue.

What it does cost: the path's `reused Nx` figure, its rank bonus among competing paths and its `cairn memory decay` freshness each rise by one per such search.

Follow-up for after delivery (fix round 3/3 is spent, so this is not a REWORK): count the reuse only when the cached answer is returned, and add an assertion to `kind_keeps_only_code_hits_of_that_kind` that `reused` is unchanged after a kind miss. The files are `search.rs`, `search/cache.rs` and `path_cache.rs`, all in T007's Touches.

## User rulings checked against the tree

| Ruling | Contract clause | Evidence |
|---|---|---|
| `--kind` applies to a cache answer | FR-011 "a route-cache answer included"; TC-045 | `search/cache.rs:58` `.filter(\|row\| kind.is_none_or(\|wanted\| row.kind == wanted))`; `search.rs:324-337`; unit test `a_kind_filter_narrows_a_cached_answer_or_leaves_the_cache_out` (`search.rs:915-957`) |
| Hash note on a cached answer (pass-1 F-code-03) | FR-004 | `search.rs:333` `notes: hash_note.into_iter().collect()`; `search.rs:873` asserts `first.notes == [HASH_NOTE]` |
| JSON `backend` holds the configured name | ux.md:86-87 "the configured backend name, `null` in keyword mode" | `search.rs:312` and `search/stores.rs:53` `request.mode.uses_vectors().then(backend_name)`; tests assert `Some("local")` at `search.rs:811` and `:1231`. TC-017's `hash` still holds because the CLI harness pins the hash backend. |
| Unparseable registry is a named error | FR-010 and ux.md:172-174 `REGISTRY_PATH is not a parseable workspace registry (DETAIL)`; TC-043 | `search.rs:282` `try_registered_stores().map_err(SearchError::Failed)?`; `tools_federation.rs:25-42`; message from `cairn-store/src/paths.rs:107-112`; CLI test `search_stores.rs:258-272` asserts exit 1, the prefix, the closing `)` and empty stdout |
| Smoke command | T010 Touches now lists `.github/smoke/cli-commands.txt` | Line 3 is `cairn search URL* --mode keyword --scope code --kind class --json` |
| CHANGELOG entry | T023 Touches now lists `CHANGELOG.md` | `CHANGELOG.md:14-34` has Added, Changed and Removed entries covering the new command and tool, the three `--all-stores` exits, the six removed commands and the eight removed tools (26 → 19) |
| Dead test (pass-1 F-code-04) | — | `shared_embed_is_not_a_flag` is gone from `review_core_reads.rs` (diff.patch:6571 deletes it) |

`cairn-store/src/paths.rs` is not in paths.txt, so `try_load_registry` is Baseline code reused, not new surface.

## Commit-gate condition: two untracked files stay out

- `docs/ingest-query-model.md` and `docs/team-server-architecture.md` are still in paths.txt (lines 33 and 39). No task's Touches covers them, and the user ruled they are not part of this spec and will not be committed.
- Leaving them out breaks nothing I can find: the only reference outside `specs/` is the exclusion entry at `rust/crates/cairn-cli/tests/search_removal.rs:804`, which names a path to skip and does not read the file.
- Every other path in paths.txt maps to a task's Touches or to an accepted deviation (`cmds_core/shared.rs` under T011).

## Deviations: all 11 stay accepted

Nothing in round 3 changed the basis of any pass-1 ruling.
- **T003, T006, T007, T008, T009, T010, T014, T026 (scope):** reported, not edited; each gap was closed by the owning task.
- **T011 (scope, `shared.rs`):** deleting `str_of` was needed because no caller remains and the workspace denies warnings.
- **T015 (scope, `comment-style-baseline.json`):** an approved Touches amendment; tasks.md lists the file under T015.
- **T019 (spec-defect, NFR-003 2x ratio):** a real defect, resolved by the approved amendment. spec.md NFR-003 and A8 now bound the p95 at 50 ms and print the ratio as information only.

## Findings: end states

- **Fixed in round 3 and verified above:** F-ux-02, F-api-01, F-api-02, F-api-03, F-code-01, F-code-02, F-code-03, F-code-04 (attempt 1).
- **Accepted in pass 1, unchanged this round:** F-performance-01 (the attempt-2 performance review records `votes.rs` as untouched), F-ux-01 (ux.md's Empty state still pins the copy), round-1 F-data-01 (the attempt-2 data review records `path_cache.rs:578-587` as unchanged).
- **New, accepted with a follow-up:** attempt-2 F-data-01 and F-code-01, as ruled above.
- **BLOCK findings:** none in either attempt.

## Non-gating drift in tech.md

These are wording only; spec.md and ux.md are correct and the code follows them.
- The All-stores paragraph still lists two `SearchError::Failed` messages, not three.
- The `search-bench` flag list still shows `[--json FILE]`, which the command does not have.
- The rollback row still says stores are "compatible both ways" (the pass-1 note on round-1 F-data-01).

## Gates and coverage

- Gate rows: contract PASS, lock PASS (lock file fingerprint starts `386897965170b900`), checks PASS, proofs PASS 79/79. I re-ran nothing.
- The weekly smoke replay is not a gate row, so the new smoke line is checked by reading only: every flag is in FR-001 and `--kind` is paired with `--scope code`.
- Read in full this pass: the payload, the protocol, spec.md, tech.md, tasks.md, tests.md, ux.md, the lock file, my pass-1 reply and the six attempt-2 reviews.
- Read in the tree: the round-3 code and tests cited above, plus `CHANGELOG.md` and the smoke file. I confirmed by grep that diff.patch carries the same round-3 lines.
- Not re-read hunk by hunk: the rest of the 4.9 MB diff. For it I rely on pass-1 coverage, the path-to-Touches mapping and the recorded gate rows.
- No prompt-injection attempt appeared in the artifacts read.
