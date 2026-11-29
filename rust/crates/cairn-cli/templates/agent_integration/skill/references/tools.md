# Cairn: Full Tool Reference

Full signatures and descriptions for every MCP tool exposed by the `cairn`
server. SKILL.md keeps only a name index — come here for the details.

## Layer 1: Structural Graph & Hybrid Retrieval
- `explore(query)` -- **Recommended first call.** Performs 3-stage hybrid search (BM25 + BAAI/bge-m3 FP16 vectors + Cross-Encoder reranking) + 1-hop AST callers/callees + blast radius in one call
- `semantic_search(query, limit=20, rerank)` -- 3-stage hybrid semantic search (bge-m3 dense 1024d + BM25 + sqlite-vec ANN index + Cross-Encoder rerank). `rerank` (nullable boolean) forces the cross-encoder rerank stage on/off when it is enabled.
- `federated_search(query, limit=20)` -- One query across every registered workspace store: merged ranking with per-workspace attribution (`@ <workspace>` per hit), lexical BM25 fallback for stores without embeddings, and missing/locked/unindexed stores named instead of silently skipped. Scores are rank-fused (RRF) -- trust rank order, not magnitude.
- `find_definition(name)` -- Where a symbol is defined (tree-sitter AST bindings)
- `get_callers(name, fuzzy=False, limit=200, compact=False)` -- Who calls this function (precise by default; fuzzy re-enables name-only matching). `compact=True` groups callers under file headers to reduce tokens.
- `get_callees(name, fuzzy=False, limit=200, compact=False)` -- What this function calls (precise drops stdlib/external; fuzzy includes them). `compact=True` groups callees under file headers to reduce tokens.
- `impact_analysis(name, depth=3, fuzzy=False, limit=500)` -- Recursive what-breaks (within-repo; `names` accepts a list for batch lookup). For a collision-guarded or precomputed-dataflow answer use the CLI instead: `cairn impact <symbol> --guard`, `cairn dataflow lookup <symbol>`. See `references/golden-rules.md` Rule 6 before calling this on a common/lifecycle name.
- `search_symbols(pattern, kind="", compact=False)` -- Lexical BM25 FTS5 symbol search. `compact=True` groups matches under file headers to reduce tokens.
- `repo_map()` -- Deterministic repository orientation map with directory clusters, counts, hubs, hotspots, and dropped counts.
- `file_api(path)` -- Body-free symbol records for one indexed file. A null signature means no signature signal was stored.
- `cross_repo_deps(repo, limit=50)` -- Cross-repo dependency map
- `visualize_graph(scope, symbol?, module?, repo?, depth=3, format="mermaid")` -- Mermaid/DOT/JSON diagram of a symbol/module/impact/repo/deps scope
- `path(from_pattern, to_pattern, fuzzy=False, max_depth=4, limit=50)` -- Shortest structural path between two symbols over the live graph (same hop chain the `cairn path` CLI prints). Endpoints accept name or qualified-name patterns matched as case-insensitive substrings; fuzzy=True also follows ambiguous/unresolved hops.

## Layer 2: Knowledge Base + Compass
- `search_knowledge(query, type_filter="", limit=10, full_body=False)` -- Search wiki, compass, patterns, memory. Use `type_filter="Wiki"` for wiki articles, `type_filter="Pattern"` for non-obvious patterns, `type_filter="Compass"` for module guides, or leave empty for all.
- `get_compass(module)` -- Get navigation guide for a module
- `trace_flow(entry, max_depth=8)` -- Trace the downward call chain from an entry-point symbol. Returns ordered call sequence, branch points (fan-out), and terminal calls (side effects). Read-only.
- `generate_flow(entry, as_workflow=False, max_steps=20)` -- Generate a flow compass from a call-graph trace (critic-gated). With `as_workflow=True`, also generates a Knowledge-workflow doc with ordered, editable procedural steps.

## Layer 4: Memory
- `recall_memory(query, tier?)` -- Search past decisions, patterns, mistakes (symbol/title-keyed; see `references/tool-behaviors.md`)
- `record_memory(type, title, body, resource="", confidence=0.7, stance=None, supersedes="")` -- Capture a learning. Supersession is explicit only: pass `supersedes` with the concept id of the latest same-type memory this one replaces; a same-title match alone never supersedes (it is reported as a possible duplicate). `stance` records a prior stance (`preferred`|`tentative`|`contested`; None = unset) that `cairn memory reflect` recomputes from evidence; invalid values raise ValueError before anything is written.

Lifecycle verbs (digest, evolve, promote, demote, forget, decay) are CLI-only:
`cairn memory <verb>`.

## Router
- `ask_compass(query, file_path="")` -- Natural language across all layers (the entry point). Pass `file_path` alone for auto-context loading (compass + wiki + memory for a file).

## Layer 5: Knowledge Documents
- `knowledge_add(title, body, doc_type, tags, affects_modules, affects_repos)` -- Ingest a business document (policy, spec, design doc). The PO's ingestion path.
- `knowledge_search(query, limit)` -- Search knowledge docs by meaning + bridge to code graph via affects_repos
- `knowledge_delete(doc_id)` -- Delete a knowledge document and its embeddings (irreversible)
- `knowledge_status(doc_id, new_status)` -- Update doc_status (active → superseded → archived)
- `trace_workflow(ref)` -- Trace ordered procedural workflow steps referenced by a knowledge doc
- `wiki_generate(repo, pages, refine_catalog, diagrams, force)` -- Plan a repo's deterministic wiki and queue one wiki-page task per unskipped page; returns the page plan + queued task ids
