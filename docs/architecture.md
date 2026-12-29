# Architecture

← [README](../README.md)

Read this when you need the system shape: what the pieces are, where state
lives, and which crate owns which job.

The same material drawn as diagrams, at seven zoom levels:
[architecture-diagrams.md](architecture-diagrams.md). This page with every
figure rendered is the HTML edition,
[diagrams/architecture.html](diagrams/architecture.html), which a browser
opens from a checkout.

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="diagrams/readme-architecture-dark.png">
  <img src="diagrams/readme-architecture.png" alt="cairn architecture: AI coding agents reach three surfaces — the MCP server over Streamable HTTP, the CLI and the dashboard — that share one local SQLite store; an LLM task queue runs off-path and writes only through a deterministic critic gate">
</picture>

## What cairn is

Cairn is a local codebase-intelligence system for AI coding agents, shipped
as one static `cairn` binary (PyPI `cairn-intel`, `scripts/install.sh`,
`cargo binstall`, `cargo install`, or a release tarball). It parses a workspace
into a SQLite symbol/call graph, searches code
by words, and keeps durable knowledge (documents, memories,
compass/wiki guides) in an Open Knowledge Format (OKF) bundle that is also
searched by meaning. Everything is
local; no LLM is called in-process — LLM-quality synthesis runs through a
decoupled task queue. The platform direction is recorded in
[ADR 0001](adr/0001-ai-platform-architecture.md).

## The three tiers

### Surfaces — how agents and humans reach cairn

| Surface | Crate | Facts |
|---|---|---|
| MCP server | `cairn-daemon` | Streamable HTTP daemon on `:9876` (one shared process, read-write default; `cairn connect` ensures it is running); exactly 19 tools; bearer-key middleware on non-loopback binds; `/healthz` payload consumed by the connect reuse-guard |
| CLI | `cairn-cli` | entry point `cairn`; the clap command tree in `cmds_*.rs`, documented in [cli-reference.md](cli-reference.md) |
| Dashboard | `cairn-cli` (`src/dashboard/` + `dashboard-assets/`, minijinja) | loopback-only `127.0.0.1:8765`; views use read-only SQLite connections, the Settings page persists the embedding knobs to `~/.cairn/config.json`; knowledge views — `/knowledge` catalog, `/knowledge/{family}/{slug}` detail with relationship panels, `/knowledge/graph` relationship canvas — render from the OKF bundle and the stored links (`knowledge_edges`, `knowledge_code_links`) |

### Core engines

| Engine | Crates | Job |
|---|---|---|
| Graph engine | `cairn-store` (schema + connection factory), `cairn-build` (scanner, rayon builder, resolver, incremental/graft, streaming closure, SCIP import), `cairn-parse` (per-language tree-sitter extraction) | scan → parse → resolve → persist the symbol/call graph; see [indexing.md](indexing.md) |
| Retrieval | `cairn-query` (`search.rs`, `search/`: the one search behind `cairn search` and MCP `search` — word search over code, and keyword and vector rankings of documents and memories, fused by RRF into one list, with memory votes and the route cache; `word_search.rs`: the code ranking, also behind `explore` and `pack`; `tools_search.rs`: symbol name and wildcard matching over FTS5, vector scan and fusion helpers; `tools_nav.rs`, `tools_flow.rs`, `tools_repo.rs`: definition lookup, callers/callees, impact, `explore`, `trace_flow`, pack; `tools_flow/story*.rs`: story → entry → flow → per-criterion gap report; `tools_flow/path_cache.rs`, `tools_flow/confirmed.rs`: confirmed flows and accepted answers reused until their symbols change, with the stored story rechecked by `cairn story --recheck`) | the query path; code is matched by words and has no vectors, while document, knowledge and memory vectors come from the `hash` embedder or an OpenAI-compatible embeddings server — default builds ship no local inference; in-process embedding lives behind the `local-embed` feature |
| Knowledge & memory | `cairn-query` (`tools_km/`, `entry_links/`, `tools_documents/`, `ingest/`, `tasks/`), dispatched by `cairn-cli` `cmds_knowledge/` | OKF document store, document import and staged ingestion, tiered agent memory with bi-temporal validity (session-captured drafts wait in a `pending` tier until reviewed), the [graph of entries and code](cli-reference.md#the-knowledge-graph) (`entry_links/` is the only writer of its links), the LLM task queue |
| Compass & wiki | `cairn-query` (`tools_wiki.rs`, `tools_flow.rs`, `skillgen.rs`) | navigation guides, architecture pages, generated skills; LLM work runs via the task queue, fact-checked by a deterministic critic |

### Resolution tiers, Rust sources, and worktree behavior

- The resolver labels every call edge `exact` / `ambiguous` / `unresolved`
  (see [indexing.md](indexing.md)).
- Rust sources use the generic tree-sitter tier with a pinned grammar. It
  records definitions and spans and resolves a call only where its syntax
  pins the target — a free function of the same file, `self.method()`,
  `Self::f()`, `Type::f()`, and a function a `use` or a module path names
  in its defining file — leaving every other call `unresolved`, and
  records `.rs` files as parser-unavailable skips when the grammar cannot load.
- `cairn.json` `include_nested_repos` defaults to false. When true, initialized
  submodules and nested child repositories are indexed once under
  parent-prefixed repo ids.

### Storage — where state lives

```
~/.cairn/                        (CAIRN_HOME overrides)
  workspaces.json                workspace abs path → store key registry
  config.json                    persisted knobs (embedding backend, written by the dashboard Settings page)
  <sha256(path)[:16]>/           one store per workspace
    .kg                          SQLite: graph + FTS5 + knowledge-side vectors + telemetry
    .knowledge/                  OKF bundle: concepts as frontmatter markdown
```

Path resolution (`cairn-cli` `store_paths.rs`): the workspace is the explicit
`--workspace`, else `CAIRN_WORKSPACE`, else the nearest registered ancestor of
the cwd, else the cwd; `CAIRN_DB` / `CAIRN_KNOWLEDGE` override the store
files inside it, and `--db` wins over `CAIRN_DB`. A command's knowledge folder
is `--knowledge`, else `CAIRN_KNOWLEDGE`, else the `.knowledge` beside `--db`,
else the store's.

## Module map

Every engine source file belongs to exactly one owning module, recorded in
[docs/modules/modules.json](modules/modules.json) and published as
[docs/modules/module-map.md](modules/module-map.md);
`cargo xtask module-map --check` fails CI when the registry and the code
drift. How to read it and where the layering is headed:
[docs/modules/index.md](modules/index.md).

| Crate | Purpose |
|---|---|
| `cairn-store` | `.kg` schema DDL, connection factory (bundled SQLite + FTS5 + sqlite-vec), the build lock and staged-swap primitives, canonical dump for parity diffs (`conn.rs`, `schema.rs`, `swap.rs`, `dump.rs`) |
| `cairn-query` | read path: the unified search over code, documents and memories (`search.rs`, `search/`), word search over symbols (`word_search.rs`), definition lookup, precise/fuzzy callers/callees, recursive impact, `explore` aggregation, flow/pack/federation tools (`tools_*.rs`); the knowledge, memory, wiki, task-queue and skill layers; document ingestion (`convert.rs`, `ingest/`); the imported-document library (`tools_documents/`: split, import, keyword tokenizer, passage search, read); the links of entries (`entry_links/`: what a text names, resolution against the index, update, reading, suggestions) |
| `cairn-embed` | embedding backends for documents, knowledge and memories, shared by embedding and the query path: the hash embedder, the OpenAI-compatible server transport, and the in-process model behind the `local-embed` feature |
| `cairn-util` | `json.dumps`-compatible JSON rendering shared by the build and query crates |
| `cairn-parse` | per-language tree-sitter symbol/edge extraction (15 languages; the Dart grammar is vendored and Kotlin is pinned to an upstream commit) |
| `cairn-build` | scanner, rayon builder, resolver, incremental/graft, streaming closure, knowledge and memory embedding, SCIP import |
| `cairn-daemon` | streamable-HTTP MCP server, bearer auth, `/healthz`, the launchd/reuse lifecycle (`server.rs`, `auth.rs`, `healthz.rs`, `lifecycle.rs`) |
| `cairn-cli` | the `cairn` binary: clap command tree (`cmds_*.rs`), dashboard server, versioned agent-install templates (manifest, refresh, flow-skill rendering) and hook runner |

`cairn viz --export FILE` writes one self-contained HTML file.

## Key data model facts

The `.kg` SQLite database (`rust/crates/cairn-store/src/schema.rs`) holds:

- **Core graph**: `repos`, `files`, `symbols`, `edges` (with
  `resolution` = `exact` / `ambiguous` / `unresolved`, `resolution_basis`
  = the tier behind an `exact` label, plus the resolver
  signal columns `ref_name` / `receiver_type` / `call_arity`), `imports`.
- **Type links** (TypeScript and JavaScript, created by a full build):
  `type_facts` (declared types per file), `routes` (NestJS routes),
  `inferred_links` (calls through an interface or abstract class; never part
  of `edges`).
- **Search**: `symbols_fts` (FTS5 over symbols, trigger-synced). Word search
  needs no table of its own: it reads `symbols` and `files`.
- **Vectors**: `knowledge_embeddings`, `memory_embeddings`,
  `document_embeddings` (one row per imported-document passage).
- **Unused**: `embeddings`, `embeddings_mv` and `term_df` stay in the schema;
  a full build leaves them empty. The statically linked `sqlite-vec` extension
  stays registered so that a store with `vec_*` tables still opens.
- **Derived**: `dataflow` (precomputed impact), `transitive_edges` (O(1)
  multi-hop calls), `closure_state` (closure staleness flag, and the files
  that a later sync must finish), `rationale` (marker-comment records).
- **Links of entries**: `knowledge_edges` (entry → entry rows: `doc_id`,
  `related_id`, `relation`, `kind` = `extracted`/`inferred`, `provenance` =
  the link's origin, `created_at`) and `knowledge_code_links` (entry → code
  rows: `doc_id`, `target_kind` = `symbol`/`file`/`folder`, `path`, `name`,
  `line`, `origin`). The `entry_links` row of `schema_meta` records what the
  links were computed from, so an update with nothing changed writes nothing.
  The entry files are the durable record and these tables an index that
  `cairn knowledge rebuild` recreates. `knowledge_doc_refs` stays in the
  schema, unused. Suggestions waiting for review and dropped pairs are not in
  the store but in `.knowledge/knowledge/link-review.json`.
- **Memory bookkeeping**: `memory_refs`, `memory_validity` (bi-temporal
  intervals), `memory_failure_signatures`.
- **Ops/telemetry**: `build_runs`, `tool_metrics`, `events`, `skipped_files`,
  `parse_errors`, `repo_build_state`, `schema_meta`.

## Runtime model

- One daemon process serves one workspace's store over loopback, and every
  client of that workspace shares it; `cairn connect` starts it on first
  dial and reuses a healthy one via `/healthz`, refusing to reuse a daemon
  whose `/healthz` `store_id` identifies a different store. Tool calls lease
  pooled, park-and-reuse SQLite connections keyed by store identity —
  read-only for reads, writable for the write tools — so a read-only daemon
  (`--read-only`) cannot land writes.
- One writer at a time: builds, incremental writers and `sync` repair take
  the `build_lock` (flock, non-blocking); a full build writes to a fresh
  `<db>.tmp` and atomically swaps it in under that lock (`--staging` adds
  the before-swap hook: empty-build refusal, closure, checkpoint), carrying
  the telemetry tables and the vectors of documents, knowledge and memories
  across; code vectors of an older index are not carried.
- Freshness: CLI read commands refresh drifted files before answering and
  defer with a stale-graph banner while a build holds the lock; `cairn
  update` (git-diff driven, also run by the git and agent hooks) is the
  incremental path. The banner names the files left unrefreshed, and the
  next read retries the repair.
- Links of entries are updated after the command or tool that changed entries
  or code, once its own locks are released: the update takes the knowledge
  folder's lock and then one SQLite write transaction, not the build lock. A
  failed update is a warning and never loses the entry or the code index.
- Telemetry is local and best-effort (`tool_metrics`, `events`);
  `CAIRN_TELEMETRY=off` disables it. Nothing leaves the machine.
