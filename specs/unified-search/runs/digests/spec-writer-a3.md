tools: Read, Bash, Write, Edit, WebSearch, WebFetch, SubagentHandback
digest: tier full · FRs 16 · tasks 26 · TCs 79 · surfaces cli, api, data, perf · risk medium · ungrounded none

Pass 3 (attempt 3): the wiring pass, plus the approved mechanical repairs. I changed only tasks.md. spec.md, tech.md, ux.md and tests.md are unchanged. Every Proves line is kept. check.py --contract-only gives PASS and exits 0. Each of TC-001..TC-079 has exactly one owning task.

Ownership:
- T010 owns TC-001..TC-046, TC-052 and TC-078, minus TC-047..TC-051 and TC-053. These are the tests in search_cli, search_ranking, search_cache (except TC-053), search_memory and search_stores.
- T012 owns TC-047, 048, 049, 050, 051, 053, 055, 066, 067, 068, 070, 071, 072 and 074.
- T016 owns TC-073.
- T019 owns TC-062..TC-065 and TC-069.
- T020 owns TC-061.
- T021 owns TC-075 and TC-079.
- T022 owns TC-060.
- T025 owns TC-077.
- T026 owns TC-054, 056, 057, 058, 059 and 076.
- Notes lines: T019 names the xtask test file and the alternate query set for TC-064. T021 says TC-079's test ships its own copy of the Baseline cases.

Repairs, as approved:
1. Each new test file is added to the Touches of every task that owns a TC in it:
   - T010: tests/search_{cli,ranking,cache,memory,stores}.rs
   - T012: tests/search_surfaces.rs and cairn-daemon tests/search_mcp.rs
   - T016: tests/search_surfaces.rs
   - T019: xtask tests/search_bench.rs
   - T021: tests/search_removal.rs

   Two files are shared, and both pairs are already serial: T012 then T016 (search_surfaces), and T021 then T026 (search_removal).
2. In T026's Touches, removed_entry_points.rs is replaced by rust/crates/cairn-cli/tests/search_removal.rs.
3. T012 now carries (after T010), so TC-016, 028, 048, 051, 052, 066..068 and 070 run only once both surfaces exist.

wave plan unified-search (exit 0):
- It admits T001, T003, T004 and T018 into the first wave.
- Every other task is deferred only by its (after …) chain. None is deferred because its Touches overlap another task's, and none is blocked.
- Overlap check over the whole task list, using docstate.touches_overlap with each task's full chain of (after …) predecessors: no two unordered tasks share a Touches path.

No deviations remain open.
