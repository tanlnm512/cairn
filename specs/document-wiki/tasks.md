# Tasks: document-wiki

**Spec**: [spec.md](spec.md)
**Delivered**: commit @ 0e2c8e13
**Released**: v0.26.0 @ 0e2c8e13
**Shipped**: PR https://github.com/tanlnm512/cairn/pull/268
- Docs impact: docs/cli-reference.md, docs/mcp-tools.md, CHANGELOG.md, README.md, rust/README.md, docs/architecture.md, docs/modules/*, docs/flows/coverage.md, agent skill references — all updated in this change (FR-029).
- Proof: TC-103 — user ruling 2026-12-14: the browser-only focus ring, focus order and 320px reflow are accepted on code-level evidence (the ui lens traced them on every attempt; automated TC-098 pins the structure); a person at the dashboard may still verify by eye later.
<!-- Full-tier status holder (burndown-free per contracts/run.md).
     - IDs are assigned once and never renumbered; dropped tasks are struck
       with the D-### decision that removed them.
     - Every task cites an existing FR-### or NFR-### and carries Touches:.
     - Every TC-### in tests.md has exactly one owning task via Proves:.
     - Only scripts/factory.py writes (in-progress), (implemented),
       (blocked), (fix n/3), and (fixed n/3).
     - Only the session ticks [x] and writes the header delivery record
       (**Delivered**: commit @ sha) at the commit gate.
     Each task leaves the repository building and its own proofs green, so
     the task that owns a test case creates the named test its Proof runs;
     tasks sharing a file are ordered with (after ...), parallel tasks hold
     disjoint path sets. -->

## Tasks

- [x] T001 (implemented) Add the counted redaction, the document-page namespace guards and the format-title readers to the knowledge layer (FR-031)
  Touches: `rust/crates/cairn-query/src/tools_km/util.rs`, `rust/crates/cairn-query/src/tools_km.rs`, `rust/crates/cairn-query/src/tools_km/bundle.rs`, `rust/crates/cairn-query/src/tools_km/validate.rs`, `rust/crates/cairn-query/src/tools_km/memory_search.rs`, `rust/crates/cairn-query/src/convert.rs`
  Proves: TC-083
- [x] T002 (implemented) (fix 3/3) (fixed 3/3) Build the document library — the passage-vector table with its swap carry, the passage splitter, the keyword tokenizer, the importer, the remover, the status counter and the passage search (FR-009) (after T001)
  Touches: `rust/crates/cairn-store/src/schema.rs`, `rust/crates/cairn-store/src/swap.rs`, `rust/crates/cairn-query/src/lib.rs`, `rust/crates/cairn-query/src/tools_documents.rs`, `rust/crates/cairn-query/src/tools_documents/split.rs`, `rust/crates/cairn-query/src/tools_documents/import.rs`, `rust/crates/cairn-query/src/tools_documents/keywords.rs`, `rust/crates/cairn-query/src/tools_documents/search.rs`, `rust/crates/cairn-query/src/tools_documents/read.rs`, `rust/crates/cairn-query/tests/wiki_documents_ranking.rs`
  Proves: TC-091
- [x] T003 (implemented) Add the import, show, remove and status commands to `cairn wiki` with their options, reports and exit codes (FR-001) (after T002)
  Touches: `rust/crates/cairn-cli/src/cmds_knowledge.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/args.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/run.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs`, `rust/crates/cairn-cli/tests/common/mod.rs`, `rust/crates/cairn-cli/tests/wiki_documents_import.rs`, `rust/crates/cairn-cli/tests/wiki_documents_reimport.rs`, `rust/crates/cairn-cli/tests/wiki_documents_pages.rs`
  Proves: TC-001, TC-002, TC-003, TC-005, TC-006, TC-007, TC-008, TC-009, TC-010, TC-011, TC-012, TC-013, TC-015, TC-017, TC-019, TC-020, TC-021, TC-023, TC-024, TC-025, TC-026, TC-027, TC-028, TC-029, TC-030, TC-031, TC-032, TC-033, TC-042, TC-056, TC-057, TC-072, TC-080, TC-081, TC-089, TC-092
- [x] T004 (implemented) Add the document passages, `--limit` and `--threshold` to `cairn wiki search` (FR-013) (after T003)
  Touches: `rust/crates/cairn-cli/src/cmds_knowledge/args.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/run.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs`, `rust/crates/cairn-cli/tests/common/mod.rs`, `rust/crates/cairn-cli/tests/wiki_documents_import.rs`, `rust/crates/cairn-cli/tests/wiki_documents_reimport.rs`, `rust/crates/cairn-cli/tests/wiki_documents_pages.rs`, `rust/crates/cairn-cli/tests/wiki_documents_search.rs`
  Proves: TC-004, TC-014, TC-016, TC-018, TC-022, TC-034, TC-037, TC-038, TC-039, TC-040, TC-041, TC-043, TC-044, TC-045, TC-046, TC-047, TC-048, TC-050, TC-051, TC-052, TC-053, TC-054, TC-055, TC-088, TC-090, TC-093, TC-094, TC-095, TC-096, TC-104
- [x] T005 (implemented) Add the read-only MCP tools `wiki_search` and `wiki_read` to the daemon catalog (FR-014) (after T002)
  Touches: `rust/crates/cairn-daemon/src/tools.rs`, `rust/crates/cairn-daemon/src/server.rs`, `rust/crates/cairn-daemon/tests/daemon_tools.rs`, `rust/crates/cairn-daemon/tests/wiki_documents_mcp.rs`
  Proves: TC-035, TC-058, TC-059, TC-060, TC-061, TC-062, TC-063, TC-075, TC-076, TC-084, TC-086
- [x] T006 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) Add the Documents section, the passage results and the reading view to the dashboard's wiki catalog (FR-015) (after T002)
  Touches: `rust/crates/cairn-cli/src/dashboard/mod.rs`, `rust/crates/cairn-cli/src/dashboard/documents.rs`, `rust/crates/cairn-cli/src/dashboard/markdown.rs`, `rust/crates/cairn-cli/src/dashboard/assets.rs`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki.html`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki_results.html`, `rust/crates/cairn-cli/dashboard-assets/templates/wiki_documents.html`, `rust/crates/cairn-cli/dashboard-assets/templates/document_page.html`, `rust/crates/cairn-cli/dashboard-assets/templates/_filters.html`, `rust/crates/cairn-cli/dashboard-assets/static/app.css`, `rust/crates/cairn-cli/dashboard-assets/static/app.js`, `rust/crates/cairn-cli/tests/dashboard_parity.rs`, `rust/crates/cairn-cli/tests/wiki_documents_dashboard.rs`
  Proves: TC-036, TC-049, TC-064, TC-065, TC-066, TC-067, TC-068, TC-069, TC-070, TC-071, TC-079, TC-085, TC-087, TC-097, TC-098, TC-101, TC-102, TC-103
- [x] T007 (implemented) Document the commands and tools in the references and change log, register the new module, regenerate the map and coverage page, re-record the changed help golden, and prove the compatibility gates (FR-029) (after T003, T004, T005, T006)
  Touches: `docs/cli-reference.md`, `docs/mcp-tools.md`, `docs/architecture.md`, `docs/modules/modules.json`, `docs/modules/module-map.md`, `docs/flows/coverage.md`, `CHANGELOG.md`, `README.md`, `rust/README.md`, `rust/crates/cairn-cli/templates/agent_integration/skill/references/tools.md`, `rust/crates/cairn-cli/templates/agent_integration/skill/SKILL.md`, `rust/golden/cli/cases.json`, `rust/crates/cairn-cli/tests/wiki_documents_compat.rs`
  Proves: TC-073, TC-074, TC-077, TC-078, TC-082, TC-099, TC-100
