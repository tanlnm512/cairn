# Cairn: Full Tool Reference

Full signatures and descriptions for every MCP tool exposed by the `cairn`
server. SKILL.md keeps only a name index — come here for the details.

## Layer 1: Structural Graph & Hybrid Retrieval

`name` takes one symbol or a comma-separated list; `names` takes a JSON array for batch lookup. Both may be given and are merged and de-duplicated; one of them is required.

- `explore(query)` -- **Recommended first call.** Performs 3-stage hybrid search (BM25 + BAAI/bge-m3 FP16 vectors + Cross-Encoder reranking) + 1-hop AST callers/callees + blast radius in one call
- `semantic_search(query, limit=20, rerank)` -- 3-stage hybrid semantic search (bge-m3 dense 1024d + BM25 + sqlite-vec ANN index + Cross-Encoder rerank). `rerank` (nullable boolean) forces the cross-encoder rerank stage on/off when it is enabled.
- `federated_search(query, limit=20)` -- One query across every registered workspace store: merged ranking with per-workspace attribution (`@ <workspace>` per hit), lexical BM25 fallback for stores without embeddings, and missing/locked/unindexed stores named instead of silently skipped. Scores are rank-fused (RRF) -- trust rank order, not magnitude.
- `find_definition(name | names, limit=50)` -- Where a symbol is defined (file:line, kind, qualified name). Use it to resolve an ambiguous name before `get_callers`/`impact_analysis`; use `search_symbols` for wildcard discovery.
- `get_callers(name | names, fuzzy=false, limit=200, compact=false)` -- Direct callers (one hop); use `impact_analysis` for the transitive blast radius. Precise by default; fuzzy re-enables name-only matching. `compact=true` groups callers under file headers to reduce tokens.
- `get_callees(name | names, fuzzy=false, limit=200, compact=false)` -- Direct callees (one hop); use `trace_flow` for ordered execution from an entry point. Precise drops stdlib/external; fuzzy includes them. `compact=true` groups callees under file headers to reduce tokens.
- `impact_analysis(name | names, depth=3, fuzzy=false, limit=500)` -- Transitive callers: what breaks if this changes (within one repo; its `Cross-repo:` line names dependent repos, and `cross_repo_deps` maps them when several repos are indexed; skip for leaf functions, use `get_callers`). For a collision-guarded or precomputed-dataflow answer use the CLI instead: `cairn impact <symbol> --guard`, `cairn dataflow lookup <symbol>`. See `references/golden-rules.md` Rule 6 before calling this on a common/lifecycle name.
- `search_symbols(pattern, kind="", compact=false)` -- Lexical BM25 FTS5 symbol search. `compact=true` groups matches under file headers to reduce tokens.
- `repo_map()` -- Deterministic repository orientation map with directory clusters, counts, hubs, hotspots, and dropped counts.
- `file_api(path)` -- Body-free symbol records for one indexed file. A null signature means no signature signal was stored.
- `cross_repo_deps(repo, limit=50)` -- Cross-repo dependency map
- `visualize_graph(scope, symbol?, module?, repo?, depth=3, format="mermaid")` -- Mermaid/DOT/JSON diagram of a symbol/module/impact/repo/deps scope
- `path(from_pattern, to_pattern, fuzzy=false, max_depth=4, limit=50)` -- Shortest structural path between two symbols over the live graph (same hop chain the `cairn path` CLI prints). Endpoints accept name or qualified-name patterns matched as case-insensitive substrings; fuzzy=true also follows ambiguous/unresolved hops.

## Layer 2: Knowledge Base + Compass
- `search_knowledge(query, type_filter="", limit=10, full_body=false)` -- Search wiki, compass, patterns, memory. Use `type_filter="Wiki"` for wiki articles, `type_filter="Pattern"` for non-obvious patterns, `type_filter="Compass"` for module guides, or leave empty for all.
- `get_compass(module)` -- Get navigation guide for a module
- `wiki_search(query, limit=10, threshold=0.3)` -- Find passages in the workspace's imported documents (pages imported with `cairn wiki import`) by meaning and by keyword: each result names the document title, heading path, page id, match kind and excerpt; read the surrounding page with `wiki_read`. Ten passages by default; `threshold` is the similarity a meaning match must reach (0.0-1.0). Never an error: an unavailable embedding backend gives keyword matches with a note, and a missing or unreadable store is named in a note.
- `wiki_read(page, section?)` -- Read one imported document page: its table of contents and text, or one section named by its heading path (as `wiki_search` prints it). Cut at 16,000 characters with a notice naming the sections to continue with. Read-only.
- `trace_flow(entry, max_depth=8)` -- Trace the downward call chain from an entry-point symbol. Returns ordered call sequence, branch points (fan-out), and terminal calls (side effects). Read-only.
- `trace_flow(story, entry?, entry_id?, max_depth=8, cache=true)` -- Story mode: map a user story or requirement (plain text, acceptance criteria as a numbered list or `AC1:` lines) to its flow in one call: the picked entry and other candidates with ids, numbered steps with `file:line`, collapsed helpers, unresolved calls where the flow leaves the repo, `found` / `NOT FOUND` / `unclear` per criterion with the evidence line, and a Mermaid diagram. Deterministic, no LLM. Pass `entry_id` from the candidates to trace a different entry. A confirmed flow (`record_memory(type="flow")`) matching the story answers first, marked `Cached:`; `cache=false` searches afresh.
- `generate_flow(entry, as_workflow=false, max_steps=20)` -- Generate a flow compass from a call-graph trace (critic-gated). With `as_workflow=true`, also generates a Knowledge-workflow doc with ordered, editable procedural steps.

## Layer 4: Memory
- `recall_memory(query, tier?)` -- Search past decisions, patterns, mistakes (symbol/title-keyed; see `references/tool-behaviors.md`). `tier` filters by memory tier: `raw`|`drafts`|`tribal`|`archived`.
- `record_memory(type, title, body, resource="", confidence=0.7, stance=null, supersedes="")` -- Capture a learning. Supersession is explicit only: pass `supersedes` with the concept id of the latest same-type memory this one replaces; a same-title match alone never supersedes (it is reported as a possible duplicate). `stance` records a prior stance (`preferred`|`tentative`|`contested`; null = unset) that `cairn memory reflect` recomputes from evidence; invalid values are rejected before anything is written.
- `record_memory(type="flow", title, body=<story text>, entry_id?)` -- Confirm the story's flow once the user agrees with it; `record_memory(type="path", tool="explore"|"semantic_search", title=<query>, body=<answering symbols in backticks>)` -- record an accepted answer. Both land in the path cache: `trace_flow(story)`, `explore` and `semantic_search` answer a matching later query from it (`Cached:` line, `cache=false` to bypass), and it expires when a symbol it names is renamed or removed.

Lifecycle verbs (digest, evolve, promote, demote, forget, decay) are CLI-only:
`cairn memory <verb>`.

## Router
- `ask_compass(query, file_path="")` -- Natural language across all layers (the entry point). Pass `file_path` alone for auto-context loading (compass + wiki + memory for a file).

## Layer 5: Knowledge Documents
- `knowledge_add(title, body, doc_type, tags, affects_modules, affects_repos)` -- Ingest a business document (policy, spec, design doc).
- `knowledge_search(query, limit)` -- Search knowledge docs by meaning + bridge to code graph via affects_repos
- `knowledge_status(doc_id, new_status)` -- Update doc_status (active → superseded → archived)
- `trace_workflow(ref)` -- Trace ordered procedural workflow steps referenced by a knowledge doc

Deleting a document (`cairn knowledge remove <doc_id>`), importing documents (`cairn wiki import <path>`) and planning the wiki (`cairn wiki generate --llm`) are CLI-only.
