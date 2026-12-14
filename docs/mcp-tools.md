# MCP Tools

← [README](../README.md)

Read this when you need the tool surface: what the 26 tools are, how they're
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
  (`explore`'s memory credit, `recall_memory`'s read-through refs,
  `record_memory`, `generate_flow`, and the path-cache reuse refs and
  expiry of `explore`, `semantic_search` and `trace_flow` with `story`). `knowledge_add` and
  `knowledge_status` write the OKF bundle directly (no SQLite connection).
  Every mutating tool (`record_memory`, `knowledge_add`, `knowledge_status`,
  `generate_flow`) is refused in read-only mode and, on a keyless daemon,
  needs an API key or `serve --allow-writes`. Bulk or irreversible mutations
  (`cairn knowledge remove`, `cairn wiki generate`) are CLI-only.

## The 26 tools by layer

**L1 — Graph** (`cairn-query` `tools_nav.rs`, `tools_repo.rs`,
`tools_search.rs`, `tools_flow.rs`; 12):

| Tool | Purpose |
|---|---|
| `explore` | recommended first call: verbatim source + call paths + depth-2 blast radius in one answer; seeds from a matching accepted path first ([path cache](#path-cache), `cache=false` skips it) |
| `find_definition` | locate a symbol's definition; `find_definition`, `get_callers`, `get_callees` and `impact_analysis` take `name` (one symbol or a comma-separated list) or `names` (a JSON array) for batch lookup |
| `get_callers` / `get_callees` | direct call relationships (precise by default, `fuzzy=true` for candidates; `get_callers` takes `strict=true` to leave out callers pinned on name uniqueness alone) |
| `impact_analysis` | recursive blast radius (precise; `strict=true` skips edges pinned on name uniqueness alone; its cross-repo dependents line honours `CAIRN_REPO_NAMESPACES`; pair with `cross_repo_deps` for public APIs) |
| `semantic_search` | the hybrid pipeline: BM25 + dense vectors fused by RRF; vectors come from the configured `CAIRN_EMBED_BACKEND` (hash by default, or an OpenAI-compatible embeddings server); a matching accepted path answers first ([path cache](#path-cache), `cache=false` skips it) |
| `search_symbols` | FTS5 name search (wildcards, substrings, camelCase) |
| `repo_map` | deterministic repository orientation with counts, hubs, hotspots, and dropped counts |
| `file_api` | body-free symbol records for one indexed file; `signature` is null when unavailable |
| `cross_repo_deps` | cross-repo consumers of a repo's API (namespaces resolve from `CAIRN_REPO_NAMESPACES`, then `cairn.json`, then the default table — same ladder as the CLI `deps` path) |
| `visualize_graph` | Mermaid/DOT/JSON rendering of a subgraph |
| `path` | shortest structural path between two symbols over the live graph (same hop chain the `cairn path` CLI prints) |

**L1 — Federation** (`tools_federation.rs`, 1):

| Tool | Purpose |
|---|---|
| `federated_search` | one query across every registered workspace store: merged ranking, per-workspace attribution, BM25 answers for embedding-less stores (even when the embed server is down), dropped stores named with their per-store error |

**L2/L3 — Knowledge base + Compass** (`tools_km/`, `tools_documents.rs`, `tools_flow.rs`; 7):

| Tool | Purpose |
|---|---|
| `ask_compass` | cross-layer router (graph + wiki + compass + memory) |
| `get_compass` | 25–35 line navigation guide for a module |
| `search_knowledge` | search OKF documents (`type_filter="Wiki"` for architecture docs) |
| `wiki_search` | passages of imported documents by meaning and by keyword, ten by default at a 0.3 meaning threshold (`limit`, `threshold`); never an error — a missing backend gives keyword matches with a note, a missing or unreadable store is named in a note, and each result names the page id and heading path to read with `wiki_read` |
| `wiki_read` | one imported document page — table of contents and text, or one section named by its heading path; cut at 16,000 characters with a notice naming the sections to continue with; read-only |
| `trace_flow` | execution-order trace through the graph; with `story` (plus optional `entry` / `entry_id`) it maps a user story to its flow: ranked entry candidates, numbered steps with `file:line`, a Mermaid diagram, and found / not_found / unclear per acceptance criterion (the same report as `cairn story`); a confirmed flow matching the story answers first ([path cache](#path-cache), `cache=false` skips it) |
| `generate_flow` | write a flow compass (+ optional workflow doc). Write tool: needs an API key or `serve --allow-writes` |

**L4 — Memory** (`tools_km/`, 2):

| Tool | Purpose |
|---|---|
| `record_memory` | capture decision / pattern / mistake / workaround (redacted + scored; optional `supersedes` concept id replaces a latest same-type memory — a same-title match alone only reports `possible_duplicate`). `type=flow` confirms a story flow (`body`: the story text, optional `entry_id`); `type=path` records an accepted `explore` / `semantic_search` answer (`title`: the query, `body`: the answering symbols, `tool`); both feed the [path cache](#path-cache). Write tool: needs an API key or `serve --allow-writes` |
| `recall_memory` | symbol/title-keyed hybrid recall; optional `tier` filter (`raw`, `drafts`, `tribal`, `archived` or `pending`); auto-captured drafts awaiting `cairn memory review` are returned only for `tier=pending` |

### Path cache

An accepted answer is stored as a `path` memory (tier `tribal`) holding the
query's weighted concepts, the entry and each step's symbol, file, role and
line. `trace_flow` with `story` (story paths only), `explore` and
`semantic_search` (any accepted path) check these first: the best path whose
concepts match the query (idf-weighted cosine of at least 0.8, a small bonus
per confirmation and reuse) and whose symbols all still resolve answers
directly, with a `Cached:` line naming the memory, the match, the counts and
the date; the search is skipped. Each hit adds a `memory_refs` row. A path
whose symbol was renamed, moved or removed expires through the memory
validity window (`valid_until`, plus `successor_symbol` when one successor
is unambiguous). `cache=false` searches afresh. On a read-only server a hit
is not counted and nothing expires. The CLI side is `cairn story --confirm`
and `--no-cache` ([cli-reference.md](cli-reference.md#cairn-story)).

Every other `cairn memory` verb is CLI-only;
[cli-reference.md](cli-reference.md#memory) lists them. The lifecycle and maintenance verbs, such as `promote`, `demote`, `evolve`,
`forget`, `decay` and `purge`, are CLI-only on purpose: they are bulk
operations an agent should not trigger mid-conversation.

**L5 — Knowledge documents** (`tools_km/`, 4):

| Tool | Purpose |
|---|---|
| `knowledge_add` | add a document concept. Write tool: needs an API key or `serve --allow-writes` |
| `knowledge_search` | semantic search over knowledge docs |
| `knowledge_status` | set a document's status (`doc_id`, `new_status`: active/superseded/archived). Write tool: needs an API key or `serve --allow-writes` |
| `trace_workflow` | workflow-definition execution trace |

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
   with `cairn wiki retry`; `cairn wiki search` and compass routing surface
   the promoted articles, `cairn wiki export --dir DIR [--force]` writes
   them out as markdown files (frontmatter preserved), and
   `cairn wiki enrich [<page-id>|--all]` queues critic-gated append-only
   extensions of promoted pages. Queue maintenance never needs store
   surgery: `cairn task drop <id>` abandons a pending/in-progress task and
   `cairn task list --kind-prefix wiki-page` lists every chain hop.

## Choosing tools

`explore` first for almost any "how does X work" question; escalate only
along its known limits (recursive callers → `impact_analysis`; execution
order → `trace_flow`; why/decisions → `ask_compass` / `recall_memory`;
synonyms → `semantic_search`). The full decision tree ships inside the
installed skill
(`rust/crates/cairn-cli/templates/agent_integration/skill/references/decision-tree.md`,
written by `cairn install-agents`).

## CLI fallback

If MCP is unavailable, every layer has a CLI equivalent — see
[cli-reference.md](cli-reference.md).
