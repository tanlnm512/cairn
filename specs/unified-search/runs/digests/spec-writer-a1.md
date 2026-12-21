tools: Read, Bash, Write, Edit, WebSearch, WebFetch, SubagentHandback
digest: tier full · FRs 16 · tasks 26 · TCs 0 · surfaces cli, api, data, perf · risk medium · ungrounded none

Repair pass on spec.md (attempt 1). Status stays draft. Every FR/NFR id is kept and no other text changed. ux.md is untouched.

Requirement texts that changed:
- FR-015: the exclusion list gained three entries, following tech.md D-007 and D-001:
  - `rust/golden/search/`, the frozen ranking oracles whose queries and hits are frozen-corpus symbols, which covers `symbol_rankings.json`;
  - in `rust/golden/cli/cases.json`, the labels, arguments and recorded output of kept cases this change does not record or re-record, where the name appears only as a frozen-corpus symbol or a seeded memory title (examples named: `callees`/`impact --json search_symbols`, the `viz` dot and json cases, `compass flow build_pack` and its variants, `memory list`). Every case this change records or re-records is still checked in full;
  - binary files.
  The earlier clause "CLI golden cases whose argument is a corpus symbol of that name" is absorbed into the second entry.
- NFR-005: names the seven kept CLI golden cases that are re-recorded, as exceptions to "replay unchanged": `--help`, `search --help`, `knowledge --help`, `memory --help`, `wiki --help`, `metrics`, `metrics --quality` (tech.md D-008).
- FR-008: a memory vote re-orders only candidates already in the top max(50, limit) entries that a code keyword or vector list contributes (FR-002), so it never adds a hit. This is the recommended option: the pool memory may touch equals the pool each ranking contributes, consistent with the confirmed design. The 0.5/61 bound is unchanged.

Validator: check.py --contract-only now reports only "TC-001..TC-077 has no owning task" (77 lines), which is expected until the wiring pass. No header, file, requirement or task failures remain.

Flag for the tech.md owner: the Threat row "a memory can only re-order candidates already in a code top-50 list" should read top max(50, limit) to match the revised FR-008.
