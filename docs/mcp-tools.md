# MCP Tools

← [README](../README.md)

Read this when you need the tool surface: what the 19 tools are, how they're
grouped, and how the server behaves. For per-tool empirical quirks, see `rust/crates/cairn-cli/templates/agent_integration/skill/references/tool-behaviors.md` (shipped with the agent skill).

![One tools/call, end to end: the initialize and tools/list handshakes, then call_tool through the dispatch, the identity lease and the connection pool to the query crate and the .kg store, with one tool_metrics row per call](diagrams/mcp-call.svg)

## Server

- Implementation: the `cairn-daemon` crate on the official `rmcp` SDK
  (`server.rs`, tool dispatch in `tools.rs` over the `cairn-query` tool
  modules).
- Transport: Streamable HTTP daemon on `:9876` — one shared process serves
  every client (`cairn connect` ensures it is running; `cairn serve
  start|stop|status|restart` manage it, `run` for the foreground daemon).
  Read-write by default; `--read-only` opens the store read-only so the
  write tools fail instead of landing. Bearer-key auth gates every path but
  `GET /healthz` (a key is mandatory on non-loopback binds; see
  [deployment.md](deployment.md)).
- `initialize` returns a short tool-routing table in the server `instructions` (exact vs partial name, meaning, how X works, before an edit, callers and blast radius, past decisions, docs, wiki and compass, call flow, story to flow, accepted answers); it names only cataloged tools.
- Every tool call is instrumented into `tool_metrics` (duration, status,
  payload sizes) — this is what `/history` and `/tokens` on the dashboard show.
- Calls run over pooled SQLite connections — the read-only flavor for the
  pure read tools, the writable flavor for the ones that may land rows
  (`explore`'s memory credit, the memory references a `search` over
  memories records for its tribal hits, `record_memory`, `generate_flow`,
  and the path-cache reuse refs and expiry of `explore`, `search` and
  `trace_flow` with `story`). `knowledge_add` and
  `knowledge_status` write the OKF bundle directly; only the link update that
  follows opens the store.
  Every mutating tool (`record_memory`, `knowledge_add`, `knowledge_status`,
  `generate_flow`) is refused in read-only mode and, on a keyless daemon,
  needs an API key or `serve --allow-writes`. Bulk or irreversible mutations
  (`cairn knowledge remove`, `cairn wiki generate`) are CLI-only.
- `record_memory`, `knowledge_add`, `knowledge_status` and `generate_flow`
  with `as_workflow` then update the [links of entries](cli-reference.md#the-knowledge-graph);
  a failed update keeps the entry and ends the reply with a warning.

## The 19 tools by layer

**Search** (`cairn-query` `search.rs` over every layer; 1): see
[search](#search) for its parameters.

| Tool | Purpose |
|---|---|
| `search` | code, documents and memories in one ranked list: code is found by words, documents and memories by words and meaning; `mode` picks hybrid, semantic or keyword ranking, `scope` narrows the layers, and every hit names its layer and a prefixed id; a docs hit names the page id and heading path to open with `wiki_read` |

**L1 — Graph** (`cairn-query` `tools_nav.rs`, `tools_repo.rs`,
`tools_flow.rs`; 10):

| Tool | Purpose |
|---|---|
| `explore` | recommended first call: verbatim source + call paths + depth-2 blast radius in one answer; starts from the [word search](cli-reference.md#word-search) hits for the query, or from a matching accepted path first ([path cache](#path-cache), `cache=false` skips it); [inferred links](#inferred-links) stand in their own block after the call paths; linked documents and decisions stand under [Knowledge](#knowledge) |
| `find_definition` | locate a symbol's definition; `find_definition`, `get_callers`, `get_callees` and `impact_analysis` take `name` (one symbol or a comma-separated list) or `names` (a JSON array) for batch lookup |
| `get_callers` / `get_callees` | direct call relationships (precise by default, `fuzzy=true` for candidates; `get_callers` takes `strict=true` to leave out callers pinned on name uniqueness alone); `get_callers` ends with an [Inferred section](#inferred-links) when a call goes through an interface or abstract class |
| `impact_analysis` | recursive blast radius (precise, then an [Inferred section](#inferred-links); `strict=true` skips edges pinned on name uniqueness alone; its cross-repo dependents line honours `CAIRN_REPO_NAMESPACES`; pair with `cross_repo_deps` for public APIs); ends with the linked documents and decisions under [Knowledge](#knowledge) |
| `repo_map` | deterministic repository orientation with counts, hubs, hotspots, and dropped counts |
| `file_api` | body-free symbol records for one indexed file; `signature` is null when unavailable |
| `cross_repo_deps` | cross-repo consumers of a repo's API (namespaces resolve from `CAIRN_REPO_NAMESPACES`, then `cairn.json`, then the default table — same ladder as the CLI `deps` path) |
| `visualize_graph` | Mermaid/DOT/JSON rendering of a subgraph |
| `path` | shortest structural path between two symbols over the live graph (same hop chain the `cairn path` CLI prints) |

**L2/L3 — Knowledge base + Compass** (`tools_km/`, `tools_documents.rs`, `tools_flow.rs`; 4):

| Tool | Purpose |
|---|---|
| `get_compass` | 25–35 line navigation guide for a module |
| `wiki_read` | one imported document page — table of contents and text, or one section named by its heading path; cut at 16,000 characters with a notice naming the sections to continue with; read-only |
| `trace_flow` | execution-order trace through the graph; with `story` (plus optional `entry` / `entry_id`) it maps a user story to its flow: ranked entry candidates, numbered steps with `file:line`, a Mermaid diagram, and found / not_found / unclear per acceptance criterion (the same report as `cairn story`, with NestJS routes as entries and [inferred](#inferred-links) steps marked; with more than 200 NestJS routes only the 200 that fit best by method, path and handler name are scored, and `entry` / `entry_id` reach the others); a confirmed flow matching the story answers first ([path cache](#path-cache), `cache=false` skips it) |
| `generate_flow` | write a flow compass (+ optional workflow doc). Write tool: needs an API key or `serve --allow-writes` |

**L4 — Memory** (`tools_km/`, 1; recall is `search` with `scope=memory`):

| Tool | Purpose |
|---|---|
| `record_memory` | capture decision / pattern / mistake / workaround (redacted + scored; optional `supersedes` concept id replaces a latest same-type memory — a same-title match alone only reports `possible_duplicate`). `type=flow` confirms a story flow (`body`: the story text, optional `entry_id`); `type=path` records an accepted `explore` / `search` answer (`title`: the query, `body`: the answering symbols, `tool`: `explore` (default) or `search`); both feed the [path cache](#path-cache). Write tool: needs an API key or `serve --allow-writes` |

### Inferred links

A TypeScript or JavaScript call through an interface or abstract class has no
exact target. `get_callers`, `impact_analysis` and `explore` show what may run
in an Inferred section after the precise rows. Each tool has its own format.

`get_callers`, also with `compact=true`, gives one row per call and
implementation:

```text
Inferred (2), calls through an interface or abstract class:
  src/orders/orders.service.ts:17  method create  (shop)  -> SqlOrderRepo.save
      via OrderRepo, implemented by SqlOrderRepo
  src/orders/orders.service.ts:17  method create  (shop)  -> InMemoryOrderRepo.save  [test]
      via OrderRepo, implemented by InMemoryOrderRepo
```

`impact_analysis` gives one row per symbol that reaches the target only through
such a call, with its depth:

```text
Inferred (2), reached through an interface or abstract class:
  depth 0  create  src/orders/orders.service.ts:17  (shop)
      via OrderRepo, implemented by SqlOrderRepo
  depth 1  create  src/orders/orders.controller.ts:11  (shop)
      calls create
```

`explore` has a block after the call paths:

```text
=== Inferred (1) ===
  save  <- may be called by  create  (orders.service.ts:17)  via OrderRepo, implemented by SqlOrderRepo
```

- The heading gives the full count; at most 20 rows are shown, test
  implementations last. Without inferred links there is no section.
- `impact_analysis` writes `Inferred (at least N)` when a walk stopped at
  `limit`.
- `get_callers` retries fuzzy by itself only when there are neither precise nor
  inferred rows, and never with `strict=true`.
- Inferred rows are not part of the precise counts. `fuzzy=true` does not
  change them. With `strict=true`, `impact_analysis` moves a symbol that leaves
  the precise part to this section when an inferred link also reaches it.
- `impact_analysis` lists test callers here too.
- `trace_flow` with `story` marks each step reached through such a link, and
  every step below it, as `inferred`. When a limit keeps implementations out,
  the report says that implementations may be missing and marks the call
  `implementations not shown` in the list of unresolved calls. An answer from a
  confirmed flow has no such list, but still says it when implementations were
  missing at the time the flow was confirmed.
- An index holds at most 200,000 inferred links, taken in order of repository,
  file path and line. Beyond that these tools can miss implementations and do
  not say so; `cairn index` and the other commands that write the index do.
- `get_callees`, `path`, `search` and all other tools leave inferred links out.

**Older indexes.** An index written before this feature still answers. When it
holds TypeScript or JavaScript code with an `implements` link, an abstract class
or a `@Controller` class, `get_callers`, `impact_analysis`, `explore` and
`trace_flow` with `story` add this line once per answer, for answers about
such code:

```text
This index has no routes or inferred links. Run `cairn index` to add them.
```

The rules and their limits are in
[indexing.md](indexing.md#declared-types-routes-and-inferred-links).

### Knowledge

`impact_analysis` and `explore` list the documents and memories
[linked](cli-reference.md#the-knowledge-graph) to the symbol (`names`) or to
the file that holds it (`about`):

```text
Knowledge (2):
  Cancel rules  [document]
      wiki/documents/cancel-rules  names cancelOrder (code name)
  Stock goes back before the refund  [memory, decision]
      memory/tribal/stock-goes-back-3f0c1a  about src/orders.ts (resource)
```

- Only current entries, without `raw` memories: symbol links first, then the
  newest. At most 5 are shown, and a last line counts the others.
- `impact_analysis` has one part per requested symbol, after its rows. A name
  that only occurs inside other names gets none.
- `explore` writes `=== Knowledge (N) ===` directly before its tribal memory
  part, for the matched symbols. A memory is never in both parts; a tribal
  memory under Knowledge keeps its stance and `How to apply` line and counts
  as recalled. The accepted path an answer comes from is not listed.
- Without a linked entry there is no part.
- On a store whose links are not built yet, either tool builds them first. A
  read-only server cannot, and answers without the part.

To see all neighbours of an entry, run `cairn knowledge related <entry>`.
Suggesting, accepting and dropping links is CLI-only
([`suggest` and `review`](cli-reference.md#cairn-knowledge-suggest-and-review)).

### Path cache

An accepted answer is stored as a `path` memory (tier `tribal`) holding the
query's weighted concepts, the entry and each step's symbol, file, role and
line. `trace_flow` with `story` (story paths only), `explore` and
`search` (any accepted path) check these first: the best path whose
concepts match the query (idf-weighted cosine of at least 0.8, a small bonus
per confirmation and reuse) and whose symbols all still resolve answers
directly, with a `Cached:` line naming the memory, the match, the counts and
the date. `search` consults the cache only in `hybrid` mode,
over `scope=code` (the cached symbols are the answer) or `scope=all` (they
are pinned first and the other layers are still searched), and never with
`all_stores=true`. Paths accepted under the earlier symbol-search tool name
keep answering. Each hit adds a `memory_refs` row. A path
whose symbol was renamed, moved or removed expires through the memory
validity window (`valid_until`, plus `successor_symbol` when one successor
is unambiguous). `cache=false` searches afresh. On a read-only server a hit
is not counted and nothing expires. The CLI side is `cairn story --confirm`
and `--no-cache` ([cli-reference.md](cli-reference.md#cairn-story)), and
`cairn search --no-cache`.

Every other `cairn memory` verb is CLI-only;
[cli-reference.md](cli-reference.md#memory) lists them. The lifecycle and maintenance verbs, such as `promote`, `demote`, `evolve`,
`forget`, `decay` and `purge`, are CLI-only on purpose: they are bulk
operations an agent should not trigger mid-conversation.

**L5 — Knowledge documents** (`tools_km/`, 3; document search is `search` with `scope=docs`):

| Tool | Purpose |
|---|---|
| `knowledge_add` | add a document concept. Write tool: needs an API key or `serve --allow-writes` |
| `knowledge_status` | set a document's status (`doc_id`, `new_status`: active/superseded/archived). Write tool: needs an API key or `serve --allow-writes` |
| `trace_workflow` | workflow-definition execution trace |

## Search

`search` is the one search tool: it ranks code, documents and memories in a
single list and mirrors `cairn search`
([cli-reference.md](cli-reference.md#cairn-search)) with the same defaults
and limits. Parameters, in catalog order:

| Parameter | Type and default | Meaning |
|---|---|---|
| `query` | string, required | symbol name, keywords or a question; must not be empty |
| `mode` | `hybrid` (default), `semantic` or `keyword` | `hybrid`: code by [word search](cli-reference.md#word-search); documents and memories by words and meaning, their keyword (BM25 / FTS5) and vector rankings fused by reciprocal rank fusion (k = 60). `semantic`: documents and memories by meaning; code has no semantic search. `keyword`: words only, with `*` wildcards on code names |
| `scope` | `all` (default), `code`, `docs` or `memory` | the layers searched: `code` the store's symbols; `docs` imported document passages, knowledge documents, and wiki and compass pages; `memory` memories; `all` every layer |
| `all_stores` | boolean, default `false` | word search over the code of every registered workspace store as one list, each hit naming its workspace; only with `scope=code` |
| `limit` | integer 1–1000, default 20 | most hits in the whole list |
| `threshold` | number 0.0–1.0, default 0.3 | similarity a docs vector hit must reach; accepted and without effect on code and in `keyword` mode, and memories keep their own cutoff |
| `cache` | boolean, default `true` | answer from an accepted path ([path cache](#path-cache)) in `hybrid` mode over `scope=code` or `all`; `false` searches afresh |
| `include_callers` | boolean, default `false` | attach each code hit's own callers and callees (precise edges, at most 5 each); only with `scope=code` |
| `kind` | string | keep only code hits of this symbol kind (`function`, `class`, `method`, …); only with `scope=code` |
| `tier` | `raw`, `drafts`, `tribal`, `archived` or `pending` | keep only memories of this tier; auto-captured drafts awaiting `cairn memory review` appear only for `tier=pending`; only with `scope=memory` |
| `as_of` | ISO-8601 date or date-time | memories as they stood at that time; only with `scope=memory` |
| `include_superseded` | boolean, default `false` | include superseded memory revisions; only with `scope=memory` |

- **Result.** A header `=== search: "QUERY" (scope SCOPE, mode MODE, N hit(s)) ===`,
  then one block per hit in rank order: `RANK. [LAYER] TITLE  LOCATION`
  with LAYER `code`, `docs` or `memory`, and `id ID · score SCORE · via
  LISTS` naming the ranked lists that found it (`keyword`, `vector`,
  `memory`, `cache`). Ids carry a layer prefix and stay the same across
  runs: `sym:` (symbol), `doc:PAGE#N` (document passage), `wiki:` (wiki or
  compass page), `know:` (knowledge document), `mem:` (memory). A memory
  hit shows its tier, refs-verified fraction and stance; docs and memory
  hits add an excerpt. Notes follow the hits, each line starting `Note: `.
- **Code and meaning.** `mode=semantic` with `scope=code` returns an error
  result (`mode=semantic does not work with scope=code: code has no semantic
  search; use mode=hybrid or mode=keyword`). `all_stores`, `include_callers`
  and `kind` need `scope=code`, so semantic mode cannot go with them. With `scope=all` code is not searched, and a
  note says so, also when nothing is found. A search over `scope=code`, or a
  default one in a workspace without documents, knowledge and memories, contacts
  no embedding server.
- **Memory re-ranking.** With code in scope (and `all_stores=false`), the
  latest revision of each `tribal` memory that matches the query and whose
  every file and symbol reference still resolves votes for the code hits
  it references, as one more fused list at half weight (a `tentative`
  memory's vote counts half; `contested`, superseded and non-tribal
  memories never vote). With `scope=code` a memory matches the query by words
  only. Votes only re-order hits the search already found, and a lifted hit
  names each memory behind it on a `boosted by` line.
- **Fallbacks.** When the query cannot be embedded, `hybrid` answers
  documents and memories from the keyword rankings with a note naming the
  backend and the reason, and `semantic` returns an error result. Under the
  hash embedder a note says its vectors reflect token overlap only. Wiki and
  compass pages have no vectors, so `semantic` mode skips them and says so. A
  layer that cannot be searched is named in a note while the other layers
  still answer.
- **Errors and empty results.** A bad value or combination returns an error
  result naming the parameter and its allowed values (`limit must be an
  integer from 1 to 1000, got VALUE`); it is never clamped or ignored. No
  hit returns `No results for 'QUERY' (scope SCOPE, mode MODE). Try scope
  all or mode keyword.`

## Wiki generation

The wiki is the agent-facing knowledge surface for the whole workspace —
code or documents. It stores two kinds with disjoint jobs: the plan
manifest (`.knowledge/_wiki/manifest.json`) records pipeline intent only
(pages, seeds, task linkage, queue attempts), while promoted `Wiki-Article`
concepts under `wiki/pages/{repo}/{page_id}` are the only record of what
exists. Lifecycle state is derived at read time — never stored.

`cairn wiki generate --llm` plans the deterministic page outline (overview +
top modules) and queues the writing work — cairn never calls an LLM itself,
so agents finish the wiki through the task queue. Planning is CLI-only; there
is no MCP tool for it:

1. Run `cairn wiki generate --llm`; it prints the page plan plus the queued
   `wiki-page` task ids — or, with `--refine-catalog`, the single
   `wiki-catalog` task id and re-run guidance (page tasks queue only after
   that task completes and its refined outline validates; invalid entries
   revert to the deterministic plan).
2. For each task id (keyed by the qualified `{repo}/{page_id}`
   resource): `cairn task show <id>` → `cairn task claim <id>` →
   write the article per the task's output spec (markdown ending in a
   `## Sources` footer; Mermaid fences only when diagrams were requested) →
   `cairn task complete <id> --result-file <path>`.
3. The deterministic critic verifies every reference against the graph. A
   passing completion is promoted as a `Wiki-Article` concept under
   `wiki/pages/{repo}/{page_id}` with the verified sources in its
   frontmatter; a failing one spawns a bounded revise cycle.
4. Track progress with `cairn wiki status` (per-page derived state
   plus a fresh/stale verdict against the repo's current HEAD; a page
   without promoted content is always `unknown`), re-queue failures
   with `cairn wiki retry`; `cairn search --scope docs` and compass routing surface
   the promoted articles, `cairn wiki export --dir DIR [--force]` writes
   them out as markdown files (frontmatter preserved), and
   `cairn wiki enrich [<page-id>|--all]` queues critic-gated append-only
   extensions of promoted pages. Queue maintenance never needs store
   surgery: `cairn task drop <id>` abandons a pending/in-progress task and
   `cairn task list --kind-prefix wiki-page` lists every chain hop.

## Choosing tools

`explore` first for almost any "how does X work" question; escalate only
along its known limits (recursive callers → `impact_analysis`; execution
order → `trace_flow`; why/decisions → `search` with `scope=memory`;
documents → `search` with `scope=docs`; exact names → `search` with
`mode=keyword`). Code is matched by words, not by meaning: for a synonym, call
`search` over every layer, where documents and memories match by meaning and
may name the code's words. The full decision tree ships inside the
installed skill
(`rust/crates/cairn-cli/templates/agent_integration/skill/references/decision-tree.md`,
written by `cairn install-agents`).

## CLI fallback

If MCP is unavailable, every layer has a CLI equivalent — see
[cli-reference.md](cli-reference.md).
