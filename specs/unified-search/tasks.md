# Tasks: unified-search

**Spec**: [spec.md](spec.md)
**Delivered**: commit @ 89eb8b01
<!-- Full-tier status holder (burndown-free per contracts/run.md).
     - IDs are assigned once and never renumbered; dropped tasks are struck
       with the D-### decision that removed them.
     - Every task cites an existing FR-### or NFR-### and carries Touches:.
     - Proves: lines are added in the wiring pass, once tests.md exists.
     - Only scripts/factory.py writes (in-progress), (implemented),
       (blocked), (fix n/3), and (fixed n/3).
     - Only the session ticks [x] and writes the header delivery record
       (**Delivered**: commit @ sha) at the commit gate.
     - Design and pitfalls per task: tech.md § Solution, § Code guide and
       the D-### it names. -->

## Tasks
- [x] T001 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Freeze the retained symbol pipeline's spike queries as a ranking oracle and point golden_search at it, green beside the old MCP goldens (FR-015, NFR-005)
  Touches: `rust/crates/cairn-query/tests/golden_search.rs`, `rust/golden/search/symbol_rankings.json`, `rust/golden/search/README.md`, `rust/golden/spike/README.md`

- [x] T002 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Rename the retained symbol pipeline (keyword_symbols, hybrid_symbols) and expose its dense and rerank stages for the search core (FR-002, FR-015) (after T001)
  Touches: `rust/crates/cairn-query/src/tools_search.rs`, `rust/crates/cairn-query/src/tools_search/tests.rs`, `rust/crates/cairn-query/src/tools_flow.rs`, `rust/crates/cairn-query/src/tools_federation.rs`, `rust/crates/cairn-query/tests/golden_search.rs`, `rust/crates/cairn-cli/src/pack.rs`, `rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs`

- [x] T003 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Expose scored memory rankings and separate knowledge-document keyword and vector rankings that take a shared env and query vector, renaming the knowledge_search module to knowledge_rank (FR-003, FR-008, FR-009)
  Touches: `rust/crates/cairn-query/src/tools_km/memory_search.rs`, `rust/crates/cairn-query/src/tools_km/knowledge_search.rs`, `rust/crates/cairn-query/src/tools_km/knowledge_rank.rs`, `rust/crates/cairn-query/src/tools_km.rs`, `rust/crates/cairn-query/src/tools_km/router.rs`, `rust/crates/cairn-query/src/tools_km/tests.rs`

- [x] T004 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Expose passage keyword and vector rankings that take a shared env and query vector, with search_passages delegating unchanged (FR-002, FR-003)
  Touches: `rust/crates/cairn-query/src/tools_documents/search.rs`

- [x] T005 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Build the search core: request validation, code, docs, generated-page and memory layer rankings, mode and fallback rules, weighted fusion, prefixed ids, kind filter and neighbors (FR-002, FR-003, FR-004, FR-005, FR-006, FR-009, FR-011, NFR-001, NFR-002) (after T002, T003, T004)
  Touches: `rust/crates/cairn-query/src/lib.rs`, `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/request.rs`, `rust/crates/cairn-query/src/search/code.rs`, `rust/crates/cairn-query/src/search/docs.rs`, `rust/crates/cairn-query/src/search/pages.rs`, `rust/crates/cairn-query/src/search/memory.rs`, `rust/crates/cairn-query/src/search/fuse.rs`, `rust/crates/cairn-query/src/search/neighbors.rs`

- [x] T006 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Add the memory vote list to the fusion with its bounded weight and boosted_by attribution (FR-008) (after T005)
  Touches: `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/votes.rs`, `rust/crates/cairn-query/src/search/fuse.rs`

- [x] T007 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Consult the route cache from search (answer for code, pin for all) and accept tool=search for path memories while legacy semantic_search paths keep answering (FR-007, FR-013) (after T006)
  Touches: `rust/crates/cairn-query/src/tools_flow/path_cache.rs`, `rust/crates/cairn-query/src/tools_flow.rs`, `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/cache.rs`, `rust/crates/cairn-query/src/search/fuse.rs`

- [x] T008 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Search the code layer of every registered store with --all-stores as one attributed list, naming unsearchable stores (FR-010) (after T007)
  Touches: `rust/crates/cairn-query/src/tools_federation.rs`, `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/stores.rs`

- [x] T009 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Render a search response as the ux.md text and JSON, with CLI and MCP spellings and the empty-result copy (FR-005, FR-006, FR-012) (after T008)
  Touches: `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/render.rs`

- [x] T010 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Replace cairn search with the unified command, its flags, exit codes and telemetry row (FR-001, NFR-004) (after T009)
  Touches: `rust/crates/cairn-cli/src/cmds_core/args.rs`, `rust/crates/cairn-cli/src/cmds_core/search.rs`, `rust/crates/cairn-cli/src/cmds_core.rs`, `rust/crates/cairn-cli/src/cmds_core/dispatch.rs`, `rust/crates/cairn-cli/src/cmds_core/graph_read.rs`, `rust/crates/cairn-cli/src/cli_rows.rs`, `rust/crates/cairn-cli/src/help.rs`, `rust/crates/cairn-cli/tests/review_core_reads.rs`, `rust/crates/cairn-cli/tests/review_core_b.rs`, `rust/crates/cairn-cli/tests/search_cli.rs`, `rust/crates/cairn-cli/tests/search_ranking.rs`, `rust/crates/cairn-cli/tests/search_cache.rs`, `rust/crates/cairn-cli/tests/search_memory.rs`, `rust/crates/cairn-cli/tests/search_stores.rs`, `.github/smoke/cli-commands.txt`
  Proves: TC-001, TC-002, TC-003, TC-004, TC-005, TC-006, TC-007, TC-008, TC-009, TC-010, TC-011, TC-012, TC-013, TC-014, TC-015, TC-016, TC-017, TC-018, TC-019, TC-020, TC-021, TC-022, TC-023, TC-024, TC-025, TC-026, TC-027, TC-028, TC-029, TC-030, TC-031, TC-032, TC-033, TC-034, TC-035, TC-036, TC-037, TC-038, TC-039, TC-040, TC-041, TC-042, TC-043, TC-044, TC-045, TC-046, TC-052, TC-078

- [x] T011 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Remove cairn semantic, cairn federated-search and cairn ask with their handlers, help entries and tests (FR-014) (after T010)
  Touches: `rust/crates/cairn-cli/src/cmds_core/args.rs`, `rust/crates/cairn-cli/src/cmds_core.rs`, `rust/crates/cairn-cli/src/cmds_core/dispatch.rs`, `rust/crates/cairn-cli/src/cmds_core/graph_read.rs`, `rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs`, `rust/crates/cairn-cli/src/cmds_core/ask_context_review.rs`, `rust/crates/cairn-cli/src/help.rs`, `rust/crates/cairn-cli/src/cmds_core/tests.rs`, `rust/crates/cairn-cli/tests/review_core_b.rs`

- [x] T012 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Add the MCP search tool, remove the eight replaced tools with their routing lines and MCP goldens, and emit search telemetry events (FR-012, FR-013, FR-014, NFR-004) (after T009) (after T010)
  Touches: `rust/crates/cairn-daemon/src/tools.rs`, `rust/crates/cairn-daemon/src/server.rs`, `rust/crates/cairn-daemon/examples/serve_search.rs`, `rust/crates/cairn-daemon/tests/daemon_tools.rs`, `rust/crates/cairn-daemon/tests/tool_metrics.rs`, `rust/crates/cairn-daemon/tests/wiki_documents_mcp.rs`, `rust/crates/cairn-daemon/tests/common/mod.rs`, `rust/crates/cairn-query/tests/km_golden.rs`, `rust/crates/xtask/src/parity.rs`, `rust/golden/mcp/**/search_symbols.json`, `rust/golden/mcp/**/semantic_search.json`, `rust/golden/mcp/**/federated_search.json`, `rust/golden/mcp/**/ask_compass.json`, `rust/golden/mcp/**/search_knowledge.json`, `rust/golden/mcp/**/knowledge_search.json`, `rust/golden/mcp/**/recall_memory.json`, `rust/crates/cairn-cli/tests/search_surfaces.rs`, `rust/crates/cairn-daemon/tests/search_mcp.rs`
  Proves: TC-047, TC-048, TC-049, TC-050, TC-051, TC-053, TC-055, TC-066, TC-067, TC-068, TC-070, TC-071, TC-072, TC-074

- [x] T013 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Remove cairn knowledge search and cairn memory search, porting their test probes to cairn search (FR-014) (after T010)
  Touches: `rust/crates/cairn-cli/src/cmds_knowledge/args.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/run.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/docs.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/memory.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/workflow.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/tests.rs`, `rust/crates/cairn-cli/tests/review_knowledge_cli.rs`, `rust/crates/cairn-cli/tests/review_knowledge_memory.rs`, `rust/crates/cairn-cli/tests/wiki_documents_compat.rs`

- [x] T014 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Remove cairn wiki search and port the document-import tests that probe through it to cairn search --scope docs (FR-014) (after T013)
  Touches: `rust/crates/cairn-cli/src/cmds_knowledge/args.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/run.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs`, `rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs`, `rust/crates/cairn-cli/tests/common/mod.rs`, `rust/crates/cairn-cli/tests/wiki_documents_compat.rs`, `rust/crates/cairn-cli/tests/wiki_documents_import.rs`, `rust/crates/cairn-cli/tests/wiki_documents_pages.rs`, `rust/crates/cairn-cli/tests/wiki_documents_reimport.rs`, `rust/crates/cairn-cli/tests/wiki_documents_search.rs`

- [x] T015 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Remove the replaced tool renderers, router and federated text from cairn-query, reword kept hints, and port the recall contract tests to scope memory (FR-014, FR-015, FR-009) (after T011, T012, T014)
  Touches: `rust/crates/cairn-query/src/tools_search.rs`, `rust/crates/cairn-query/src/tools_search/tests.rs`, `rust/crates/cairn-query/src/tools_km/tools.rs`, `rust/crates/cairn-query/src/tools_km.rs`, `rust/crates/cairn-query/src/tools_km/router.rs`, `rust/crates/cairn-query/src/tools_km/tests.rs`, `rust/crates/cairn-query/src/tools_federation.rs`, `rust/crates/cairn-query/src/tools_flow.rs`, `rust/crates/cairn-query/src/tools_flow/path_cache.rs`, `rust/crates/cairn-query/src/tools_nav.rs`, `rust/crates/cairn-query/src/tools_nav/tests.rs`, `rust/crates/cairn-query/tests/km_golden.rs`, `rust/crates/cairn-query/tests/federation_walk.rs`, `scripts/hooks/comment-style-baseline.json`

- [x] T016 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Report the empty-result rate and backend mix from search events in cairn metrics and the dashboard (NFR-004) (after T012)
  Touches: `rust/crates/cairn-cli/src/cmds_lifecycle/metrics.rs`, `rust/crates/cairn-cli/src/dashboard/data.rs`, `rust/crates/cairn-cli/tests/dashboard_parity.rs`, `rust/crates/cairn-cli/tests/search_surfaces.rs`, `rust/crates/cairn-cli/dashboard-assets/templates/health.html`
  Proves: TC-073

- [x] T017 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Point the Grep/Glob hook hint and the doctor memory hint at cairn search and MCP search (FR-015) (after T010)
  Touches: `rust/crates/cairn-cli/src/agent_hooks/search_hint.rs`, `rust/crates/cairn-cli/src/cmds_doctor/store_checks.rs`

- [x] T018 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Author the search benchmark corpus: seeded documents, knowledge, memories and pages over conduit-mini, at least 10 labelled queries per class, and the cairn-repo query set (FR-016)
  Touches: `rust/golden/bench/search/README.md`, `rust/golden/bench/search/documents/`, `rust/golden/bench/search/seed/`, `rust/golden/bench/search/queries.json`, `rust/golden/bench/search/cairn-queries.json`, `rust/golden/bench/README.md`

- [x] T019 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Add cargo xtask search-bench: frozen fixture build, recall@10 and top-3 report, the in-suite quality gate test, the p95 latency bound and the cairn-repo report (FR-016, NFR-003) (after T008, T018)
  Touches: `rust/crates/xtask/src/search_bench.rs`, `rust/crates/xtask/src/search_bench/`, `rust/crates/xtask/src/main.rs`, `rust/golden/bench/search/fixture/`, `rust/crates/xtask/tests/search_bench.rs`
  Proves: TC-062, TC-063, TC-064, TC-065, TC-069
  Notes: TC-062..TC-065 live in the xtask package's test suite (`rust/crates/xtask/tests/search_bench.rs`); TC-064 runs the benchmark on a query set other than the committed one.

- [x] T020 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Drop the ask and ask-flow approaches and their baseline entries from flow-bench (FR-015) (after T011)
  Touches: `rust/crates/xtask/src/flow_bench.rs`, `rust/crates/xtask/src/flow_bench/score.rs`, `rust/golden/bench/baseline.json`
  Proves: TC-061

- [x] T021 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Update the CLI golden command set: delete the removed cases, add search cases, and re-freeze only the search and D-008 labels (FR-014, FR-015, NFR-005) (after T011, T014, T016)
  Touches: `rust/crates/xtask/src/cli_golden.rs`, `rust/golden/cli/cases.json`, `rust/crates/cairn-cli/tests/search_removal.rs`
  Proves: TC-075, TC-079
  Notes: TC-079's test ships its own copy of the Baseline CLI golden cases, so a shallow clone without commit 73645bef still runs it.

- [x] T022 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Rewrite the agent templates, skill references and skill evals to use search (FR-015) (after T010, T012)
  Touches: `rust/crates/cairn-cli/templates/`
  Proves: TC-060

- [x] T023 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Document cairn search and MCP search with every option and state 19 tools across the user docs and their doc-reading test (FR-015) (after T010, T012, T014)
  Touches: `README.md`, `docs/cli-reference.md`, `docs/mcp-tools.md`, `docs/architecture.md`, `CONTRIBUTING.md`, `SECURITY.md`, `.github/PULL_REQUEST_TEMPLATE.md`, `docs/release-checklist.md`, `rust/crates/cairn-cli/tests/wiki_documents_compat.rs`, `CHANGELOG.md`

- [x] T024 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Redraw the architecture diagrams for the search tool and 19 tools (FR-015) (after T012)
  Touches: `docs/architecture-diagrams.md`, `docs/diagrams/`

- [x] T025 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Register the search module and update the module map and flow registries to the new surfaces (FR-015, NFR-005) (after T015, T016, T017, T019, T020)
  Touches: `docs/modules/`, `docs/flows/`, `rust/crates/xtask/src/flow_coverage.rs`
  Proves: TC-077

- [x] T026 (implemented) (fix 1/3) (fixed 1/3) (fix 2/3) (fixed 2/3) (fix 3/3) (fixed 3/3) Add the workspace test that runs the FR-015 whole-word scan for removed entry-point names (FR-015) (after T021, T022, T023, T024, T025)
  Touches: `rust/crates/cairn-cli/tests/search_removal.rs`
  Proves: TC-054, TC-056, TC-057, TC-058, TC-059, TC-076
