tools: Read, Bash, Write, Edit, WebSearch, WebFetch, SubagentHandback
digest: tier full · FRs 16 · tasks 26 · TCs 0 · surfaces cli, api, data, perf · risk medium · ungrounded none

Pass 2 (attempt 2): wrote tech.md and tasks.md. spec.md and ux.md are unchanged. Proves: lines are left for the wiring pass, so TCs is 0. check.py --contract-only shows only "TC-001..TC-077 has no owning task" (expected until wiring). There are no other FAILs. No two parallel tasks share a Touches path (checked with docstate.touches_overlap over the after-graph).

Follow-up on the coordinator's message:
- FR-008 pool: the two tech.md lines that assumed a fixed 50 now read "top max(50, limit) entries a code keyword or vector list contributes". These were the memory-vote candidate rule in Solution and the untrusted-memory Threat row. No other tech.md or tasks.md text assumes a fixed 50 pool. The remaining max(50, limit) mentions already match FR-002.
- FR-015: T026 runs the whole-word scan with exactly FR-015's exclusion list. That includes rust/golden/search/, binary files, and the frozen-corpus output of kept cases.json cases this change does not record or re-record. Every case this change records or re-records is checked in full. The D-007 decision text now says this. Its consequence is resolved, because spec.md carries the exclusions.
- NFR-005: T021 re-freezes only the new search cases plus the seven named cases (--help, search --help, knowledge --help, memory --help, wiki --help, metrics, metrics --quality). The D-008 consequence now cites NFR-005's exceptions.
- I changed nothing else and added no Proves lines.

Open decision settled (D-001): T001 freezes the spike queries of the two MCP goldens as rust/golden/search/symbol_rankings.json. It stores ranked rows, not prose. golden_search then asserts the retained pipeline against this file. It lands first, and the MCP goldens are deleted in T012, after T002 and the core (T005-T009).

Design: new module cairn_query::search (D-010). It embeds the query once and passes it through every layer (D-003), fuses with weighted RRF, and votes memory at 0.5 (D-004). Legacy semantic_search path memories display as `search` (D-005). The benchmark fixture is a frozen store (D-006). Internal names spelled like removed tools are renamed (D-002).

No deviations remain open. The two earlier ones (the FR-015 exclusions and the NFR-005 re-record list) are now settled in spec.md.

Risk notes for the session: the xtask cli-golden and parity replay tests run against target/release artifacts. The CLI replay is expected to diverge from T010 until T021. Run both replays after T021.
