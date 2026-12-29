# Cairn: Full Tool Reference

Full signatures and descriptions for every MCP tool exposed by the `cairn`
server. SKILL.md keeps only a name index — come here for the details.

## Search

- `search(query, mode="hybrid", scope="all", all_stores=false, limit=20, threshold=0.3, cache=true, include_callers=false, kind?, tier?, as_of?, include_superseded=false)` -- One ranked list over code, documents and memories. Each hit names its layer (`code`, `docs`, `memory`), an id, its score and the rankings that found it (`via keyword+vector`, plus `memory` or `cache`). `mode`: `hybrid` searches code by words, documents and memories by words and meaning; `semantic` searches documents and memories by meaning; `keyword` searches by words only. Code has no semantic search: its words are matched one by one in symbol names, qualified names, file paths and doc comments, names split at `_` and case changes, more and rarer words rank higher, and `*` wildcards work on names. `semantic` with `scope="code"` is an error; with `scope="all"` code is left out and a `Note:` says so. `scope`: `code`, `docs` (document passages, knowledge documents, wiki and compass pages), `memory`, or `all`. `limit` caps the whole list (1-1000); `threshold` is the similarity a docs vector hit must reach (0.0-1.0, no effect on code or in keyword mode). With `scope="code"` only (so not with `mode="semantic"`): `all_stores` searches the code of every registered workspace store and names each hit's workspace, `include_callers` attaches each hit's precise callers and callees (at most 5 each), `kind` keeps one symbol kind. With `scope="memory"` only: `tier` (`raw`|`drafts`|`tribal`|`archived`|`pending`), `as_of` (an ISO-8601 date: memories as they stood then), `include_superseded`. A tribal memory lifts the code hits it names, by a bounded amount, and the hit says `boosted by` that memory. A docs passage hit names the page id and heading path to pass to `wiki_read`. A layer that cannot be searched is named in a `Note:` line while the others still answer. A bad value or combination is an error naming the parameter; nothing is clamped. Scores are rank-fused -- trust rank order, not magnitude.

## Layer 1: Structural Graph & Code Search

`name` takes one symbol or a comma-separated list; `names` takes a JSON array for batch lookup. Both may be given and are merged and de-duplicated; one of them is required.

- `explore(query)` -- **Recommended first call.** Starts from the word search over code (as `search` with `scope="code"`), then adds 1-hop AST callers/callees and the blast radius in one call. Its `Knowledge` part lists the entries linked to the matched symbols and their files
- `find_definition(name | names, limit=50)` -- Where a symbol is defined (file:line, kind, qualified name). Use it to resolve an ambiguous name before `get_callers`/`impact_analysis`; use `search(pattern, scope="code", mode="keyword")` for wildcard discovery.
- `get_callers(name | names, fuzzy=false, limit=200, compact=false)` -- Direct callers (one hop); use `impact_analysis` for the transitive blast radius. Precise by default, then an `Inferred` section with calls through an interface or abstract class; fuzzy re-enables name-only matching. `compact=true` groups callers under file headers to reduce tokens.
- `get_callees(name | names, fuzzy=false, limit=200, compact=false)` -- Direct callees (one hop); use `trace_flow` for ordered execution from an entry point. Precise drops stdlib/external; fuzzy includes them. `compact=true` groups callees under file headers to reduce tokens.
- `impact_analysis(name | names, depth=3, fuzzy=false, limit=500)` -- Transitive callers: what breaks if this changes (within one repo; its `Cross-repo:` line names dependent repos, and `cross_repo_deps` maps them when several repos are indexed; skip for leaf functions, use `get_callers`). Its `Inferred` section names symbols that reach this one only through an interface or abstract class. Its `Knowledge` section lists the documents and decisions linked to the symbol asked for or its file. For a collision-guarded or precomputed-dataflow answer use the CLI instead: `cairn impact <symbol> --guard`, `cairn dataflow lookup <symbol>`. See `references/golden-rules.md` Rule 6 before calling this on a common/lifecycle name.
- `repo_map()` -- Deterministic repository orientation map with directory clusters, counts, hubs, hotspots, and dropped counts.
- `file_api(path)` -- Body-free symbol records for one indexed file. A null signature means no signature signal was stored.
- `cross_repo_deps(repo, limit=50)` -- Cross-repo dependency map
- `visualize_graph(scope, symbol?, module?, repo?, depth=3, format="mermaid")` -- Mermaid/DOT/JSON diagram of a symbol/module/impact/repo/deps scope
- `path(from_pattern, to_pattern, fuzzy=false, max_depth=4, limit=50)` -- Shortest structural path between two symbols over the live graph (same hop chain the `cairn path` CLI prints). Endpoints accept name or qualified-name patterns matched as case-insensitive substrings; fuzzy=true also follows ambiguous/unresolved hops.

## Layer 2: Knowledge Base + Compass

Search wiki and compass pages and imported documents (pages imported with `cairn knowledge import`) with `search(query, scope="docs")`.

- `get_compass(module)` -- Get navigation guide for a module
- `wiki_read(page, section?)` -- Read one imported document page: its table of contents and text, or one section named by its heading path (as a `search` docs hit names it). Cut at 16,000 characters with a notice naming the sections to continue with. Read-only.
- `trace_flow(entry, max_depth=8)` -- Trace the downward call chain from an entry-point symbol. Returns ordered call sequence, branch points (fan-out), and terminal calls (side effects). Read-only.
- `trace_flow(story, entry?, entry_id?, max_depth=8, cache=true)` -- Story mode: map a user story or requirement (plain text, acceptance criteria as a numbered list or `AC1:` lines) to its flow in one call: the picked entry and other candidates with ids, numbered steps with `file:line`, collapsed helpers, unresolved calls where the flow leaves the repo, `found` / `NOT FOUND` / `unclear` per criterion with the evidence line, and a Mermaid diagram. Deterministic, no LLM. Pass `entry_id` from the candidates to trace a different entry. A confirmed flow (`record_memory(type="flow")`) matching the story answers first, marked `Cached:`; `cache=false` searches afresh.
- `generate_flow(entry, as_workflow=false, max_steps=20)` -- Generate a flow compass from a call-graph trace (critic-gated). With `as_workflow=true`, also generates a Knowledge-workflow doc with ordered, editable procedural steps.

## Layer 4: Memory

Search past decisions, patterns and mistakes with `search(query, scope="memory")` (title- and symbol-keyed; see `references/tool-behaviors.md`); `tier` filters by memory tier.

- `record_memory(type, title, body, resource="", confidence=0.7, stance=null, supersedes="")` -- Capture a learning. Supersession is explicit only: pass `supersedes` with the concept id of the latest same-type memory this one replaces; a same-title match alone never supersedes (it is reported as a possible duplicate). `stance` records a prior stance (`preferred`|`tentative`|`contested`; null = unset) that `cairn memory reflect` recomputes from evidence; invalid values are rejected before anything is written.
- `record_memory(type="flow", title, body=<story text>, entry_id?)` -- Confirm the story's flow once the user agrees with it; `record_memory(type="path", tool="explore"|"search", title=<query>, body=<answering symbols in backticks>)` -- record an accepted answer. Both land in the path cache: `trace_flow(story)`, `explore` and `search` answer a matching later query from it (`Cached:` line, `cache=false` to bypass), and it expires when a symbol it names is renamed or removed.

Lifecycle verbs (digest, evolve, promote, demote, forget, decay) are CLI-only:
`cairn memory <verb>`.

## Layer 5: Knowledge Documents

Search knowledge documents with `search(query, scope="docs")`.

- `knowledge_add(title, body, doc_type, tags, affects_modules, affects_repos)` -- Ingest a business document (policy, spec, design doc).
- `knowledge_status(doc_id, new_status)` -- Update doc_status (active → superseded → archived)
- `trace_workflow(ref)` -- Trace ordered procedural workflow steps referenced by a knowledge doc

Deleting a document (`cairn knowledge remove <doc_id>`), importing documents (`cairn knowledge import <path>`), reading an entry's neighbours (`cairn knowledge related <entry>`), suggesting and reviewing links (`cairn knowledge suggest` / `review`; only the user decides what is accepted or dropped) and planning the wiki (`cairn wiki generate --llm`) are CLI-only.
