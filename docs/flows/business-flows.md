# Cairn business flows

Durable context map of the cairn workspace (`rust/crates/*`), traced from source.
All paths are relative to the repo root; code is located by `file::symbol`, not
line number — find a symbol with `cairn def <symbol>` or `rg -n "fn <symbol>"`.
Canonical reference: flow IDs are stable across PRs, tests, and
[coverage.md](coverage.md). The IDs run from F1 to F9; F5 is retired and not reused. Registry and refresh commands: [index.md](index.md).

Workspace layout: `cairn-store` (SQLite schema/conn/swap), `cairn-parse` (tree-sitter
parsers), `cairn-build` (scan/parse/resolve/overlay/embedding index), `cairn-query`
(all read-side logic + knowledge/memory/documents), `cairn-daemon` (streamable-HTTP
MCP server + shared-daemon lifecycle), `cairn-cli` (clap CLI, dashboard, agent
wiring), `xtask` (dev/release tooling only — not a business flow).

Entry surfaces (from source, not docs):

- MCP: 18 tools registered in `rust/crates/cairn-daemon/src/tools.rs::catalog`
  (`catalog()`), dispatched by name at `tools.rs::dispatch`.
- CLI: `rust/crates/cairn-cli/src/cli.rs` flattens three families:
  `CoreCommand` (`cmds_core/args.rs`), `KnowledgeCommand` (`cmds_knowledge/args.rs`),
  `SystemCommand` (`cmds_system.rs`); dispatch in `cli.rs`. Names cairn no
  longer offers get a one-line answer before parsing
  (`cairn-cli/src/removed.rs::removed_line`).
- Dashboard: axum router in `rust/crates/cairn-cli/src/dashboard/mod.rs`
  (~35 routes, read-only except settings, loopback-only; enforced in
  `cmds_dashboard.rs`).

Storage layout: one SQLite store per workspace at
`~/.cairn/<store-key>/.kg` with the `.knowledge/` bundle beside it
(`rust/crates/cairn-cli/src/store_paths.rs::resolve_store`); registry of workspaces at
`~/.cairn/workspaces.json` (`rust/crates/cairn-store/src/paths.rs`).

## F1: Graph indexing / build pipeline

- Entry points:
  - `rust/crates/cairn-cli/src/cmds_core/index.rs::index` (CLI `index`; a full build, or one repository with `--repo`, shown step by step through `builder.rs::build_graph_observed`)
  - `rust/crates/cairn-cli/src/cmds_core/census.rs::census` (CLI `census`; preview through `cairn-build/src/census.rs::take_census`, no store; may add excludes to `cairn.json`)
  - `rust/crates/cairn-cli/src/cmds_core/build_update.rs::import_scip` (CLI `import-scip`)
  - `rust/crates/cairn-cli/src/cmds_lifecycle/sync.rs::run_sync` (CLI `sync`; every file that differs from the index, or `--diff-ref` for the files git names, or `--file` for one file; `cairn update` is its hidden alias, which installed git hooks may still call)
  - Drift self-repair on read paths: `cmds_core/shared.rs::fresh_conn`/`refresh_probe` → `incremental::repair_changed`
- Modules/crates: `cairn-build` (scanner, builder, resolver, incremental, closure,
  scip), `cairn-parse`, `cairn-store` (schema, swap)
- Steps (full build):
  1. `cmds_core/index.rs::index` → `cairn_build::builder::build_graph_observed`; build lock via `cairn_store::swap::build_lock`.
  2. Guard: refuse to keep/replace an existing store when the scan finds nothing (`builder.rs`; a full build only).
  3. Scan workspace → `scanner::scan_workspace`; repos discovered via `discover_repo_records`, respecting gitignore (`cairn-build/src/gitignore.rs`).
  4. Full build writes into a staged store (`swap.rs::staging_path`) and swaps atomically (`swap.rs::install_staged`); `index --repo` rebuilds one repo in place with a `repo_build_state` marker (`builder.rs`). The swap carries the vectors of documents, knowledge and memories over and drops the code vectors of an older store, saying so once on stderr.
  5. Populate: repos upsert, then a rayon parse pool calling `parse_language_file` (`rust/crates/cairn-build/src/parse_dispatch.rs`; 15 languages — python/php/ruby/dart/kotlin/java/go/rust/c/cpp/csharp/swift/objc/ts/js).
  6. Insert pass: `builder.rs::insert_parsed_file` writes files/symbols/edges/imports, and for TypeScript and JavaScript `links.rs::insert_file` writes `type_facts` and `routes`; parse failures become `parse_errors` rows, never aborts.
  7. Resolve pass: `crate::resolver::resolve_repo_edges` per repo pins edge targets → exact/ambiguous/unresolved counts; `resolver.rs::resolve_declared_calls` resolves TypeScript and JavaScript calls by the receiver's declared type (`type_index.rs`).
  8. Import edges materialized (`builder.rs::materialize_import_edges`), then configured SCIP indexes applied as an edges-only overlay via `scip/overlay.rs::apply_scip_overlay`, degrading to tree-sitter edges on failure (importer in `rust/crates/cairn-build/src/scip/`); an indexer starts only while `CAIRN_SCIP_COMMANDS` is set. Then `links.rs::rebuild` fills `inferred_links`, at most 200,000 rows; the command says on stderr when links are missing.
  9. With `--with-closure` the builder runs `closure.rs::build_transitive_closure`: in the staged store before the swap, or in the live store after a `--repo` build. Build-run telemetry follows (`cmds_core/build_update.rs::record_full_build`).
  10. Incremental `sync`: drift detection `incremental.rs::detect_changed_result` feeds `incremental.rs::reindex_paths`, which `--file` calls for its one path; `--diff-ref` runs `incremental.rs::incremental_update_repos`. Every path holds the build lock (`swap::open_locked`). Declared calls and `inferred_links` are recomputed for the whole store; a stopped run leaves `unfinished_sync:` rows in `closure_state`, and the next run that covers the same repositories finishes it. A sync from one repository of a shared index keeps the links of the others. A closure the store already had is rebuilt after a change (not with `--file`). Every form but `--file` then runs the memory-decay pass (see F6).
- Data stores: `.kg` SQLite tables `repos, files, symbols, edges, imports, parse_errors, skipped_files, repo_build_state, build_runs, transitive_edges, closure_state, rationale`, and `type_facts, routes, inferred_links`, which a full build creates (schema in `rust/crates/cairn-store/src/schema.rs`); staged store file + atomic swap (`swap.rs`); optional repo-root `cairn.json` SCIP config (`rust/crates/cairn-build/src/config.rs`; this repo carries none).
- Output surfaces: CLI stdout (summary via `display`/`Rail`); `build_runs` rows feed `cairn metrics --builds` and the dashboard history views.
- Test touchpoints: `builder_parity.rs`, `builder_scip_overlay.rs`, `incremental_detect.rs`, `incremental_graft.rs`, `resolver_semantics.rs`, `scip_import.rs`, `closure_semantics.rs` (cairn-build/tests); `index_command.rs`, `index_compat.rs`, `index_equivalence.rs`, `index_safety.rs`, `index_performance.rs`, `census_command.rs`, `nest_routes.rs`, `typed_receivers.rs`, `inferred_links.rs`, `import_scip_output.rs`, `update_file.rs`, `sync_forms.rs`, `init_hooks.rs`, `impact_guard.rs` (cairn-cli/tests); `parser_golden.rs` (cairn-parse/tests); inline `#[cfg(test)]` in builder/resolver/scip/embeddings modules.
- Notes: freshness is enforced pull-style by CLI read commands (`cmds_core/shared.rs` drift probe + repair); `sync --file` takes the same build lock as a full build; `embed` takes it only while removing and storing vectors.

## F2: Graph query & navigation path

- Entry points:
  - MCP: `find_definition`, `get_callers`, `get_callees`, `impact_analysis`, `path`, `explore`, `trace_flow`, `visualize_graph`, `repo_map`, `file_api` — catalog rows in `rust/crates/cairn-daemon/src/tools.rs::catalog`; dispatch arms in `tools.rs::dispatch`.
  - CLI: `def`, `callers`, `callees`, `impact`, `path`, `grep`, `map`, `tree`, `rationale`, `viz`, `context`, `story` — handlers under `cmds_core/` (`graph_read.rs`, `grep_map_rationale_blast.rs`, `ask_context_review.rs`, `story.rs`, `viz.rs`); `impact --diff` reaches what the git changes touch (`blast.rs`).
  - Dashboard: graph/inspect/suggest/neighbors routes (`dashboard/mod.rs`) over `dashboard/data.rs::inspect_symbol`.
- Modules/crates: `cairn-query` (`tools_nav.rs`, `word_search.rs`, `tools_search.rs` name patterns, `tools_flow.rs`, `tools_repo.rs`, `graph.rs` + `graph/`, `blast.rs`, `grep.rs`, `skillgen.rs`), `cairn-cli` (handlers)
- Steps (get_callers, representative):
  1. MCP `call_tool` (`rust/crates/cairn-daemon/src/server.rs`) → `tools::dispatch` → `nav::callers_text` (`rust/crates/cairn-query/src/tools_nav.rs`).
  2. `callers_data` resolves the symbol by exact `symbols.name` match and reads precise edges from `edges` (resolved `target_id`), adds inferred callers from `inferred_links` (`graph/inferred.rs`), and retries fuzzy (name-match, `resolution='unresolved'`) when both are empty; test-symbol filtering by path patterns. The exact → qualified → substring ladder belongs to `tools_nav.rs::find_definition`, not to `get_callers`.
  3. A banner names any repository an interrupted build left marked `building`; results carry no per-file staleness banner.
  4. Core traversal lives in `graph.rs` (`get_callers`, `get_callees`) and its submodules: `graph/impact.rs::impact_analysis` (closure fast path via `transitive_edges`, DFS fallback; recursive callers), `graph/inferred_impact.rs::inferred_impact` (symbols that reach the target only through an inferred link), `graph/trace.rs::trace_flow`, `graph/symbol_path.rs::find_symbol_paths`, `graph/viz.rs`.
  5. `explore` (`rust/crates/cairn-query/src/tools_flow.rs`) aggregates: word-search seeds (`terms.rs::code_symbols` → `word_search.rs::word_symbols`) → 1-hop callers/callees → source spans → depth-2 blast radius → memory + rationale rendering (bundle-aware).
  6. `cairn story` and `trace_flow` with `story` run the story pipeline (`rust/crates/cairn-query/src/tools_flow/story.rs`): parse title and criteria, reading business terms as code words (`story_text.rs`, `terms.rs`; managed by `cairn term`) → rank route registrations, stored NestJS routes (above 200, only the 200 best by method, path and handler name) and name-matched functions (`story_entry.rs`) → trace the picked entry with `graph/trace.rs::trace_flow_opts` in call-site order, adding inferred branches (`with_inferred`) and collapsing helpers → judge each criterion over the steps' source lines (`story_gaps.rs`). Before ranking, `tools_flow/path_cache.rs` looks for a confirmed flow (a `path` memory written by `cairn story --confirm` or `record_memory` type=flow) whose concepts match the story and whose step symbols all still resolve; a hit replays its steps at their current lines and skips ranking and tracing, a stale one gets `valid_until` (and a `successor_symbol`) through `tools_km::write_validity`. `explore` and `search` (scope code or all, hybrid mode) check the same cache, including `record_memory` type=path answers. A confirmed flow also stores the story, each criterion's verdict, a hash per step and a fingerprint of the covered code; `cairn story --recheck` (`tools_flow/confirmed.rs::recheck`) re-runs the stored story from its entry and reports each flow as unchanged, changed, drifted or broken, and the CLI renders every confirmed flow as a `cairn-flow-<slug>` skill (`agent_install/flow_skills.rs`, re-rendered when the fingerprint changes after `story --confirm`, `record_memory` type=flow, `index`, `sync` or `sync --file`).
  7. CLI `context` (`cmds_core/ask_context_review.rs`) prints the entries linked to a file and its symbols (`entry_links/read.rs::entries_for_file`), then the best memory for the file's stem that they do not already show.
- Data stores: `.kg` tables `symbols, files, edges, imports, transitive_edges, rationale, routes, inferred_links`; source files read from the workspace for spans (`tools_flow.rs read_source_spans`).
- Output surfaces: MCP text result (truncation capped, overridable via `CAIRN_MAX_RESULT_CHARS` — see F8); CLI stdout (tables/JSON via `json_compat`); dashboard HTML/JSON fragments.
- Test touchpoints: `nav_golden.rs`, `flow_golden.rs`, `km_golden.rs` (cairn-query/tests), `daemon_tools.rs`, `inferred_mcp.rs` (cairn-daemon/tests), `impact_guard.rs`, `inferred_output.rs`, `inferred_isolation.rs`, `older_index.rs`, `story_routes.rs`, `dashboard_parity.rs`, `name_matches.rs`, `context_links.rs` (cairn-cli/tests); inline tests in `graph/tests.rs`, `tools_nav/tests.rs`, `blast.rs`, `grep.rs`, `skillgen.rs`.
- Notes: precise-versus-name-match resolution semantics are the core contract (empty precise ≠ unused). Finding symbols by name or words is `search --scope code` (F3).

## F3: Search & embedding index

- Entry points:
  - MCP: `search` (catalog + `search_text` dispatch in `rust/crates/cairn-daemon/src/tools.rs`).
  - CLI: `search` (`rust/crates/cairn-cli/src/cmds_core/search.rs`); `embed` (`cmds_core/semantic_embed.rs`), `knowledge embed` and `memory embed` for the vectors of documents, knowledge and memories.
  - Dashboard: `/embeddings` route (`dashboard/mod.rs`).
- Modules/crates: `cairn-query::search` (one ranking path over every layer; `request.rs`, `code.rs`, `docs.rs`, `memory.rs`, `votes.rs`, `cache.rs`, `fuse.rs`, `neighbors.rs`, `render.rs`), `cairn-query::word_search` (code ranking), `cairn-query::tools_search` (name patterns, cosine scan, rank fusion), `cairn-build::embed_pass` and `embeddings` (index side), `cairn-embed` (backends, feature-gated bge-m3)
- Steps:
  1. Request: `SearchRequest` validates the CLI flags (`RawRequest::validate`) or the MCP arguments (`SearchRequest::from_mcp`, strict, never clamped) — `query`, `mode` (hybrid | keyword | semantic), `scope` (all | code | docs | memory), `limit`, `threshold`, `cache`, `include_callers`, `kind`, `tier`, `as_of`, `include_superseded`.
  2. Backend resolution: `search::run` resolves `cairn-embed::semantic_env` (`CAIRN_EMBED_BACKEND` → Hash | Server | Native) only when the search may use vectors (`may_use_vectors`: not keyword mode, not scope code, and for scope all in hybrid mode only when the bundle holds documents, knowledge or memories); otherwise it makes no network call and `backend` is null. The query is embedded at most once; when it cannot be (backend unavailable, embed error, or no searched layer holds vectors for the model) `hybrid` keeps the keyword lists and notes the fallback, `semantic` fails. `semantic` with scope code is a usage error; with scope all it leaves code out and says so.
  3. Route cache: for scope code or all in hybrid mode, `search/cache.rs` asks `tools_flow/path_cache.rs::lookup_cached_answer` for an accepted path (F2); scope code answers from it, scope all pins its symbols first.
  4. Layer rankings of prefixed ids: code `sym:` is one word ranking (`terms.rs::code_symbols` → `word_search.rs::word_symbols`, over name, qualified name, path and doc comment, for the query and what its business terms make of it, filtered by `kind`); document passages `doc:` (`tools_documents/search.rs::passage_rankings`), knowledge documents `know:` (`keyword_knowledge_docs`, `vector_knowledge_docs`) and memories `mem:` (`rank_memories`, F6) each give a keyword and a vector list. A layer that cannot be read is named in a note while the others answer.
  5. Memory votes (`search/votes.rs`): verified tribal memories that name a code candidate inside the top `max(50, limit)` add a bounded-weight vote and show as `boosted by`.
  6. Fusion: weighted RRF (k=60) over every list (`search/fuse.rs`), ordered by score then id, with symbols named as the query is moved first (`search/code.rs::exact_names_first`); each hit lists the rankings that found it (`via`). `include_callers` attaches callers and callees to code hits (`search/neighbors.rs`).
  7. Index build: code has no vectors. `cairn embed` removes the vectors of deleted files, then embeds the document passages, knowledge documents and memories that lack a current one (`tools_documents/import.rs::passage_backlog`, `embed_pass::knowledge_backlog`/`memory_backlog`, `embed_pass::run`). `knowledge embed` (`embed_knowledge`), `memory embed` (`embed_memory`) and `knowledge import` each cover one of the three.
- Data stores: `.kg` tables `symbols`, `files`, `symbols_fts` (name patterns), `knowledge_embeddings`, `memory_embeddings`, `document_embeddings`; the `.knowledge/` bundle; native model cache under the cairn home. The tables `embeddings` and `embeddings_mv` of older stores are unused.
- Output surfaces: `search/render.rs` — text for both surfaces (flag spellings per surface) and JSON for the CLI `--json`; MCP text; dashboard embeddings view. The daemon emits a `semantic_backend` event for each answered vector-mode search and an `empty_result` event for a search without hits (`cairn metrics --quality`).
- Test touchpoints: `search_cli.rs`, `search_ranking.rs`, `search_cache.rs`, `search_memory.rs`, `search_without_generated_pages.rs`, `search_surfaces.rs`, `code_word_search.rs`, `knowledge_semantic.rs`, `code_vectors_removed.rs`, `embed_command.rs` (cairn-cli/tests), `search_mcp.rs` (cairn-daemon/tests), `golden_search.rs`, `native_embed.rs` (cairn-query/tests), `embeddings_parity.rs` (cairn-build/tests), `search_bench.rs` (xtask/tests); inline tests in `word_search.rs`, `embed_pass.rs`, `search.rs`, `search/*.rs`, `tools_search/tests.rs`.
- Notes: scores are RRF fusion numbers. `cargo xtask search-bench` gates recall@10 and top-3 over a frozen fixture, plus the code-scope figures of the queries labelled with code.

## F4: Knowledge base

- Entry points:
  - MCP: `knowledge_add`, `knowledge_status`, `trace_workflow`, `generate_flow`, `wiki_read` — catalog + dispatch in `rust/crates/cairn-daemon/src/tools.rs`; knowledge documents and imported document pages are found through `search` with scope docs (F3).
  - CLI: `knowledge *` (`rust/crates/cairn-cli/src/cmds_knowledge/run.rs::run_knowledge`), `knowledge workflow add/trace/sync` (`run_workflow`), `knowledge import/show/list/remove` also serve imported document pages (`import.rs`, `docs.rs`, `wiki_documents.rs`), `skill generate` (→ `rust/crates/cairn-query/src/skillgen.rs`), `validate`/`validate-paths`/`verify`.
- Modules/crates: `cairn-query::tools_km` (OKF concept store, knowledge rankings, workflows), `cairn-query::ingest` (doc parsing/classification), `cairn-query::tools_documents` (imported documents), `cairn-query::skillgen`, `cairn-query::entry_links` (links of entries), `cairn-cli::cmds_knowledge`
- Steps:
  1. All knowledge lives as OKF markdown concepts in the `.knowledge/` bundle: `tools_km/bundle.rs::Bundle` with path-escape validation, lock guard (`BundleLockGuard`), read/write/list (`read_concept`/`write_concept`), and an append-only update log.
  2. `knowledge_add` → `add_document` — writes the concept file; `tools_km/knowledge_rank.rs` ranks knowledge documents as separate keyword (`keyword_knowledge_docs`) and vector (`vector_knowledge_docs` over `knowledge_embeddings`) lists for `search`.
  3. `knowledge import` splits markdown, PDF and DOCX files into pages under `wiki/documents/` with passage keywords and vectors (`tools_documents/import.rs`); `wiki_read` and `knowledge show` print a page.
  4. `generate_flow` traces a symbol's calls and writes a workflow document (`tools_km/flow_workflow.rs::generate_flow_tool`); `trace_workflow` replays it (`tools_km/workflow.rs::trace_workflow`), and `workflow sync` re-traces it from its entry symbol (`sync_workflow`).
  5. Links of entries (documents and memories): after a command that writes entries or changes the index, `rust/crates/cairn-cli/src/link_update.rs::after` calls `entry_links/update.rs::update_store`, which computes the links between entries and from entries to code out of the entry files and the graph (`mentions.rs`, `resolve.rs`) and stores them when they changed. `knowledge related` (`entry_links/read.rs::neighbours`), `impact` and `explore` (`read.rs::entries_for_symbols`) and `context` (F2) read them; `knowledge suggest` / `review` (`entry_links/suggest.rs`, `tools_km/link_review.rs`) propose links that only the user accepts or drops.
  6. `validate` checks the form of every concept file (`check_bundle`), and `verify` scores one file with the deterministic critic (`tools_km/critic.rs::critic_concept`); no LLM takes part.
- Data stores: `.knowledge/` directory tree (`knowledge/`, `wiki/documents/`, `memory/`); `knowledge/link-review.json` (suggested and dropped links); `.kg` tables `knowledge_embeddings`, `document_embeddings`, and `knowledge_edges` and `knowledge_code_links` (written by `entry_links/update.rs`). Other files that an earlier version left in the folder stay as they are.
- Output surfaces: MCP text; CLI stdout; dashboard `/knowledge/*`, `/wiki`, `/documents/*`, `/memory` routes.
- Test touchpoints: `km_golden.rs` (cairn-query/tests), `daemon_tools.rs`, `knowledge_import.rs`, `knowledge_links.rs`, `knowledge_links_shown.rs`, `knowledge_links_mcp.rs`, `knowledge_links_dashboard.rs`, `knowledge_links_safety.rs`, `knowledge_links_compat.rs`, `knowledge_links_performance.rs`, `knowledge_graph_updates.rs`, `knowledge_suggest.rs`, `knowledge_guidance.rs`, `generate_flow_workflow.rs`, `wiki_documents_import.rs`, `wiki_documents_pages.rs`, `leftover_files.rs` (cairn-cli/tests); inline tests in `tools_km/tests.rs`, `entry_links/*.rs`, `ingest/tests.rs`, `skillgen.rs`.

## F6: Memory lifecycle

- Entry points:
  - MCP: `record_memory`, and `search` with scope memory (catalog + dispatch in `rust/crates/cairn-daemon/src/tools.rs`).
  - CLI: `search --scope memory`; `memory record|reflect|evolve|timeline|capture|review|list|stats|digest|promote|decay|embed|batch-critic|forget|demote|purge|consolidate` (`rust/crates/cairn-cli/src/cmds_knowledge/run.rs::run_memory`).
  - Implicit: decay pass runs after every `cairn sync` without `--file` (`rust/crates/cairn-cli/src/cmds_lifecycle/sync.rs`); agent session hooks capture memories (`rust/crates/cairn-cli/src/agent_hooks.rs`, `hooks run` entrypoint in `cmds_system.rs`).
- Modules/crates: `cairn-query::tools_km` (memory section), `cairn-cli::agent_hooks`
- Steps:
  1. Record: `record_memory` → `capture_memory`: strip private data → bundle lock → supersession detection (an explicit `supersedes` concept id — same type, latest — replaces the old concept and carries the chain in `memory_supersedes`; a same-type same-title match alone never supersedes, it is reported back as `possible_duplicate`) → `create_memory` → `score_memory` (graph-verification of file/symbol refs, where a body with no refs scores 0.5, and the weighted score counts `critic_score` — weights sum to 1.0 so a ref-less memory at default confidence lands in drafts, not tribal) → tier by score (`tier_for_score`; raw/drafts/tribal/archived; `memory capture` from the session-end hook bypasses scoring and writes `pending` drafts instead; without a usable `CAIRN_LLM_BACKEND` agent it says so and writes nothing) → `store_memory` writes the concept under `.knowledge/memory/<tier>/`.
  2. Recall: `search` with scope memory → `search/memory.rs` → `rank_memories`: separate keyword and `memory_embeddings` vector lists under the `tier`, `include_superseded` and `as_of` filters, refs-verified fractions recomputed live. The MCP tool credits read-through refs by writing `memory_refs` rows for tribal hits keyed by the session id (`record_references_batch`); `explore` and skill generation recall through `recall_for_code`, where symbol names match by words and only the user query is embedded. Tribal memories that name code also vote on code candidates in every search that covers code (F3).
  3. Quality loop: `reflect_store` sets each memory's stance and refreshes `memory_refs_baseline` — it never moves tiers; the tier comes from the score. Tier moves happen in `evolve_memory` (drafts→tribal rescore), `batch_critic` (drafts rescored: promote to tribal, keep as drafts, or archive below the raw cutoff — the archive path moves the concept to `memory/archived/`), `demote_memory`, and `consolidate_memories`. `promote_memory` takes a memory out of the tiers: it writes a knowledge document of kind decision under `knowledge/decision/`, moves the links to it and removes the memory file.
  3b. Review: `memory review` lists the `pending` drafts, `--keep` moves one to tribal with a "reviewed" history entry (and embeds it), `--drop` deletes it, and listing expires drafts older than 14 days. Drafts are excluded from recall, search, the digest, the path cache and supersession; only `search` with tier pending returns them; the `session_start` hook prints them for the agent to put to the user.
  4. Decay/purge: `decay` (raw after 7d / tribal after 90d-default staleness measured from the last recall, falling back to creation time) — invoked by `cairn sync` (skippable with `--no-decay`) and `cairn memory decay`; `purge` deletes archived older than N days. Every memory write path (capture, reflect, evolve, consolidate, promote, demote, decay, batch-critic) runs under the bundle lock, and tier moves rewrite `memory_refs`/`memory_embeddings` keys onto the new concept id.
  5. Embedding for semantic recall: `memory embed` → `embed_memory`, or `cairn embed` with the other two corpora (`rust/crates/cairn-build/src/embeddings.rs`, `embed_pass.rs`).
- Data stores: `.knowledge/memory/{raw,drafts,tribal,archived,pending}/` concept files + update log; `.kg` tables `memory_refs`, `memory_failure_signatures` (recurrence gate for `--recurrence-key`), `memory_embeddings`, `memory_validity`.
- Output surfaces: MCP text (score/tier/refs-verified); CLI stdout; dashboard `/memory`, `/memory/{tier}/{slug}` routes.
- Test touchpoints: `km_golden.rs` (cairn-query/tests), `daemon_tools.rs`, `memory_capture_skip.rs`, `memory_promote_document.rs`; inline tests in `tools_km/tests.rs`.
- Notes: tiers are directories — the concept's file location is its tier, and the score/tier can be recomputed at any time from the graph. `explore` (F2) credits the memories it renders into `memory_refs` in the query layer (`tools_flow.rs`); the daemon passes the session id through.

## F7: Cross-repo analysis

- Entry points:
  - MCP: `cross_repo_deps` (catalog + dispatch in `rust/crates/cairn-daemon/src/tools.rs`).
  - CLI: `deps`, `tree` — handlers in `rust/crates/cairn-cli/src/cmds_core/graph_read.rs`.
- Modules/crates: `cairn-query::graph` (`mod cross_repo`), `cairn-cli`
- Steps:
  1. `cross_repo_deps`: imports in `repo` resolving to another repo's namespace → deps; reverse direction → dependents. On every path namespaces resolve through `graph/cross_repo.rs::resolve_namespaces`: the `CAIRN_REPO_NAMESPACES` env override first, then the workspace `cairn.json`, then the default table.
- Data stores: `.kg` `imports`/`edges` for cross-repo evidence; the workspace `cairn.json`.
- Output surfaces: MCP text and CLI text or `--json`.
- Test touchpoints: `flow_golden.rs` (cross_repo_deps golden); see docs/flows/coverage.md.
- Notes: cross-repo reach also surfaces inside `impact_analysis` output (per AGENTS.md; the graph layer includes cross-repo consumer reach).

## F8: MCP daemon serving & shared-daemon lifecycle

- Entry points:
  - CLI: `serve [start|stop|status|restart]` (`rust/crates/cairn-cli/src/cmds_serve.rs`), `connect` (`rust/crates/cairn-cli/src/cmds_connect.rs`), `install-agents`/`hooks` wiring (`rust/crates/cairn-cli/src/cmds_agents.rs`, `agent_install/orchestrate.rs`).
  - HTTP: `POST /mcp` (streamable HTTP MCP), `GET /healthz` (`rust/crates/cairn-daemon/src/server.rs`).
- Modules/crates: `cairn-daemon` (server, tools, auth, conn_pool, healthz, lifecycle), `cairn-cli` (cmds_serve, cmds_connect, cmds_doctor)
- Steps:
  1. `cairn connect`: reuse-guard against the live daemon's `/healthz` `store_id`, with the db path as the fallback when `store_id` is absent (`reuse_decision` — a daemon serving a foreign store aborts), then under `mcp-connect.lock` → `lifecycle::ensure_daemon_running` starts the shared daemon on `127.0.0.1:9876` (`DEFAULT_PORT`), holding the `mcp-daemon.lock` start lock, sweeping stray same-store daemons first (`sweep_strays`); a keyless non-loopback bind is refused before any plist write (`keyless_remote_bind_refused`), and a start that loads but never turns healthy unloads the launchd job instead of crash-looping. macOS persists it as a launchd plist (`render_plist`/`write_plist_file`) under `~/Library/LaunchAgents`, with the log under `~/Library/Logs`.
  2. Serving: `serve_config` refuses keyless non-loopback binds, builds `ToolCtx` (per-instance connection pool, `conn_pool.rs`; store-swap invalidation reopens pooled conns) and mounts the rmcp `StreamableHttpService` at `/mcp` with `/healthz` beside it; optional bearer gate middleware (`bearer_gate`, key resolution in `rust/crates/cairn-daemon/src/auth.rs`).
  3. MCP call: `CairnServer::call_tool` → `spawn_blocking(tools::dispatch)` → text result capped (`truncate_result`, default 60k chars, overridden by `CAIRN_MAX_RESULT_CHARS`) → success/error `CallToolResult`.
  4. Health: `healthz::payload` reports store reachability, read-only flag, degradation count; the full store path is exposed only to requests presenting the bearer key — loopback peers without the key see the file name (`db_field`).
  5. Agent wiring: `install-agents` writes shared skills/commands/agents to `.agents/` (workspace `./.agents/` or global `~/.agents/`) and symlinks client directories (`.claude/`, `.factory/`, `.zcode/`, `~/.gemini/config/skills/`) into `.agents/`, reading templates from `rust/crates/cairn-cli/templates/agent_integration/`; git post-commit/post-checkout hooks drive `cairn sync`; `doctor --fix` repoints stale stdio/SSE registrations to the daemon URL and repairs broken user-owned hook binary paths (`rust/crates/cairn-cli/src/cmds_doctor/fix.rs`).
- Data stores: one store per daemon (a daemon serving a foreign workspace is refused, not adopted); `.kg` (pooled, WAL pragmas per `tools.rs` tests); `~/.cairn/` daemon home: pidfile, log, launchd plist, `mcp-connect.lock`, `mcp-daemon.lock` (`lifecycle.rs`); client config files under `.claude/` etc.
- Output surfaces: MCP JSON-RPC over streamable HTTP (write tools `record_memory`/`knowledge_add`/`knowledge_status`/`generate_flow` exposed alongside reads, gated per the key policy); healthz JSON; CLI lifecycle messages; log file.
- Test touchpoints: `daemon_tools.rs`, `auth_lifecycle.rs`, `tool_metrics.rs`, `tests/common/mod.rs` (cairn-daemon/tests); inline tests in `tools.rs`, `conn_pool.rs`, `auth.rs`, `lifecycle.rs`, `cmds_connect.rs`, `cmds_serve.rs`.
- Notes: the daemon records a `tool_metrics` row per dispatched call (`ToolCtx::record_tool_metrics`, best-effort, read-only stores skip); doctor/dashboard history read it.

## F9: Read-only web dashboard

- Entry points:
  - CLI: `cairn dashboard` (`rust/crates/cairn-cli/src/cmds_dashboard.rs`, default port 8765; loopback guard; serve in the same file).
  - HTTP: router in `rust/crates/cairn-cli/src/dashboard/mod.rs` — overview `/`, `/workspaces`, `/projects`, `/health`, graph exploration `/graph*`, palette, `/history(.csv|.json)`, `/tokens*`, `/chains`, `/memory`, `/knowledge*`, `/wiki` (imported documents), `/documents/{*page}`, `/embeddings`, `/database`, `/settings` (+POST save/parity-check), editor endpoints `/editor/*`.
- Modules/crates: `cairn-cli::dashboard` (mod, data, kb, env, settings, markdown, shell, workspaces, assets), reading through `cairn-query`/direct SQL
- Steps:
  1. `AppState::new` holds optional db path + knowledge dir; stores enumerated from `CAIRN_HOME`.
  2. Graph/data pages query via `dashboard/data.rs` helpers over `open_store`: symbol inspect/suggest, health, history from `tool_metrics`/`build_runs`, editor payloads.
  3. Knowledge/document/memory pages render bundle concepts through `dashboard/kb.rs` + `markdown.rs`; the settings POST writes `~/.cairn/config.json` unless `CAIRN_READ_ONLY` is set (then it refuses and reports that nothing was saved), mirrored with the CLI env/config chain (`dashboard/settings.rs`, parity-checked).
  4. Static assets/templates embedded from `rust/crates/cairn-cli/dashboard-assets/` (`dashboard/assets.rs`); the shell is server-rendered (`dashboard/shell.rs`).
- Data stores: `.kg` read-only; `.knowledge/` read-only; `~/.cairn/config.json` (settings writes); `~/.cairn/workspaces.json` (store enumeration).
- Output surfaces: dashboard HTML/CSV/JSON views (loopback only, read-only by construction except settings).
- Test touchpoints: `dashboard_parity.rs` (cairn-cli/tests); inline tests across `dashboard/*.rs` (`data.rs`, `kb.rs`, `env.rs`, `settings.rs`, `markdown.rs`, `shell.rs`, `workspaces.rs`, `assets.rs`).
- Notes: settings save is the only mutating route (and refuses under `CAIRN_READ_ONLY`); parity with CLI behavior is enforced by `rust/crates/cairn-cli/src/parity.rs` + the dashboard_parity test.

## Summary

| Flow | Entry surface | Core modules | Store | Test touchpoints (count) | Notes |
|---|---|---|---|---|---|
| F1 Indexing/build | CLI index/census/import-scip/sync | cairn-build (scanner/census/builder/resolver/links/incremental/scip/closure), cairn-parse | .kg (repos/files/symbols/edges/imports/type_facts/routes/inferred_links/…), staged swap | 23 | pull-style drift repair keeps freshness; sync --file holds the build lock, embed takes it per batch |
| F2 Graph query | MCP nav/flow tools + CLI def/callers/…/context/story | cairn-query (tools_nav, tools_flow, graph, blast, grep) | .kg (symbols/edges/transitive_edges/routes/inferred_links) | 13 (+inline graph/tools_nav) | name matches answer when nothing precise is found; an interrupted-build banner from `repo_build_state` |
| F3 Search | MCP search + CLI search/embed | cairn-query::search, word_search, tools_search, cairn-build::embed_pass/embeddings, cairn-embed | .kg (symbols, symbols_fts, knowledge_embeddings, memory_embeddings, document_embeddings) + .knowledge/ | 15 (+inline search/*) | one weighted-RRF ranking path over every layer; code is ranked by words only and never embeds |
| F4 Knowledge | MCP knowledge_*/trace_workflow/generate_flow/wiki_read + CLI knowledge/skill | cairn-query::tools_km, tools_documents, entry_links, ingest, skillgen | .knowledge/ bundle + .kg knowledge_* and document_embeddings tables | 17 (+inline) | knowledge and imported documents are found through search scope docs; links of entries follow the entry files and the index |
| F6 Memory lifecycle | MCP record_memory + search scope memory + CLI memory * + sync decay | cairn-query::tools_km (memory), cairn-cli::agent_hooks | .knowledge/memory/{raw,drafts,tribal,archived,pending} + .kg memory_* tables | 4 (+inline) | Decay piggybacks on `cairn sync`; refs crediting via session ids |
| F7 Cross-repo | MCP cross_repo_deps + CLI deps/tree | cairn-query::graph::cross_repo | per-workspace .kg | 1 | namespaces from env, then cairn.json, then the default table |
| F8 MCP daemon | CLI serve/connect/install-agents + HTTP /mcp /healthz | cairn-daemon (server/tools/auth/conn_pool/healthz/lifecycle) | .kg (pooled), ~/.cairn daemon home (mcp-connect.lock, mcp-daemon.lock), launchd plist | 5 | every dispatched call records a tool_metrics row (read-only stores skip) |
| F9 Dashboard | CLI dashboard + HTTP routes | cairn-cli::dashboard | .kg/.knowledge read-only, ~/.cairn/config.json | 1 (+inline dashboard/*) | Loopback-only; settings save is the sole mutating route (refuses under CAIRN_READ_ONLY) |

Cross-cutting: `search/fuse.rs` is the one fusion step for search (F3) and memory hits (F6); `rrf_fuse` (`tools_search.rs`) still fuses inside memory recall (`explore`, skills) and `search_passages` (the dashboard Documents view). Every read surface resolves the same store layout (`store_paths.rs`);
every MCP tool is a thin dispatch arm over a `cairn-query` function, so CLI and MCP
share one core; `xtask` (golden recording, CLI smoke, parity, release bump) is dev
tooling, excluded from the business-flow set.
