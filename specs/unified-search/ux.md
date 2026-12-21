# UX: unified-search

**Spec**: [spec.md](spec.md)

The surfaces are a terminal command and an MCP tool result, both plain
text, plus a JSON document for scripts. There is no screen, no prompt and
no interactive step. Uppercase words below (QUERY, SCOPE, N, …) stand for
values; everything else is literal.

## Flows

### Agent searches over MCP (FR-012, FR-005, FR-006)
1. The agent calls `search` with `query` and, optionally, `scope`, `mode`
   and `limit`. There is no other search tool to choose.
2. The result text is the merged ranked list (Populated state). Each hit
   names its layer and id; a docs hit names the page id and heading path
   to pass to `wiki_read`.
3. With no hits the result says so and suggests a wider scope or another
   mode (Empty state). A bad parameter returns an error result naming the
   parameter and its allowed values; the agent corrects it and calls
   again.

### Developer searches at the terminal (FR-001)
1. `cairn search "QUERY"` searches every layer in hybrid mode.
2. Hits print to stdout, notes after them. Exit 0.
3. With no hits: stderr `No results for 'QUERY'.`, exit 1. A bad flag:
   stderr `Error: …`, exit 2. A semantic search that cannot embed the
   query: stderr `Error: …`, exit 1, with the backend named so the
   developer knows to run `cairn doctor`.

### Script reads JSON (FR-001, FR-006)
1. `cairn search --json "QUERY"` prints one JSON document on stdout and
   nothing else there; notes go into its `notes` list.
2. The exit code follows the text mode: 0 with hits, 1 without, 2 on a
   usage error (no JSON document is printed on a usage error).

### Accepted answer from the route cache (FR-007)
1. Scope `code`: the cached symbols are the answer; the `Cached:` line
   comes right after the header and tells how to search afresh.
2. Scope `all`: the cached symbols are pinned first, marked `via cache`,
   and the rest of the list follows.

## Screens & surfaces

### Text output (CLI stdout and the MCP result text)
- **Purpose**: read the best hits across layers in rank order and see why
  each ranks where it does.
- **Primary action**: run the command or call the tool; the first hit is
  the best answer.
- **Layout & hierarchy**:
  - Header: `=== search: "QUERY" (scope SCOPE, mode MODE, N hit(s)) ===`
  - With a cache hit, the next line is the route cache's `Cached:` line,
    ending `; --no-cache searches afresh` on the CLI and `; cache=false
    searches afresh` over MCP.
  - One block per hit, in rank order. Line 1:
    `RANK. [LAYER] TITLE  LOCATION`, where LAYER is `code`, `docs` or
    `memory`, and:
    - code — TITLE is `KIND QUALIFIED_NAME`, LOCATION is
      `FILE:LINE  [REPO]`;
    - docs passage — TITLE is `DOCUMENT TITLE › HEADING PATH`, LOCATION is
      `page PAGE_ID`;
    - generated page or knowledge document — TITLE is the page or document
      title, LOCATION is its concept id;
    - memory — TITLE is `TYPE "MEMORY TITLE"`, LOCATION is
      `(TIER, refs-verified=FRACTION[, stance=STANCE])` followed by
      ` [SUPERSEDED]` or ` [STALE]` when they apply, as memory recall
      prints today.
  - Line 2: `   id ID · score SCORE · via LISTS`, SCORE with 4 decimals,
    LISTS the `+`-joined names of the ranked lists that found the hit:
    `keyword`, `vector`, `memory`, `cache`.
  - Optional lines, in this order:
    - `   boosted by MEMORY_ID "MEMORY TITLE" (stance STANCE)` — one line
      per voting memory; `(stance none)` when it has none;
    - `   > EXCERPT` — docs and memory hits, the first 200 characters of
      the matching text on one line;
    - `   workspace WORKSPACE_PATH` — with `--all-stores`;
    - `   callers: KIND NAME (FILE), …` and `   callees: …` — with
      `--include-callers`, omitted when empty.
  - Notes: after a blank line, one line each, every line starting
    `Note: `.

### JSON output (`--json`)
- **Purpose**: the same answer for scripts.
- **Primary action**: parse stdout as one JSON object.
- **Layout & hierarchy**: keys, in this order:
  - `query` (string), `scope`, `mode`, `backend` (the configured backend
    name, `null` in keyword mode);
  - `cached` — `null`, or an object with `tool`, `intent`, `match`,
    `confirmed`, `reused`, `since`;
  - `hits` — a list; each hit has `rank`, `layer`, `id`, `title`,
    `location`, `score`, `via` (list of list names), `boosted_by` (list of
    objects with `id`, `title`, `stance`, possibly empty), `excerpt`
    (string or `null`), and per layer:
    - code: `kind`, `name`, `qualified_name`, `file_path`, `line`, `repo`,
      plus `callers` and `callees` with `--include-callers`;
    - docs: `source` (`passage`, `page` or `knowledge`), `page_id` and
      `heading_path` for passages;
    - memory: `tier`, `stance`, `refs_verified`, `superseded`;
    - with `--all-stores`: `workspace`;
  - `notes` — a list of strings, without the `Note: ` prefix;
  - `errors` — with `--all-stores` only: an object keyed by workspace path.

### MCP tool entry (`tools/list`)
- **Purpose**: let an agent pick scope and mode instead of a tool.
- **Primary action**: the description says, in one sentence, that `search`
  ranks code, documents and memories in one list, that `scope` narrows the
  layers and `mode` picks keyword, semantic or hybrid ranking, and that
  `wiki_read` opens a docs hit by page id and heading path.
- **Layout & hierarchy**: parameters in the FR-012 order, each with its
  default and allowed values in its description.

## States

| Screen / flow | Empty | Loading | Populated | Error | Disabled / unauthorized |
|---|---|---|---|---|---|
| CLI text | stderr `No results for 'QUERY'.`; exit 1 | none — the command prints once when done | header, hit blocks, notes; exit 0 | usage: `Error: …` naming the flag, exit 2; semantic embed failure or missing store: `Error: …`, exit 1 | `CAIRN_READ_ONLY` and keyless daemons do not limit search; telemetry is simply not written |
| CLI `--json` | document with `"hits": []`; exit 1 | none | document; exit 0 | usage errors print no document (stderr only), exit 2; exit-1 errors print no document | as above |
| MCP result | `No results for 'QUERY' (scope SCOPE, mode MODE). Try scope all or mode keyword.` | none | the text output | error result with the same message as the CLI, parameter names in place of flags | as above |
| Hybrid degraded | — | — | keyword-only hits plus the fallback note | — | — |
| Layer unavailable | — | — | other layers' hits plus a note naming the layer | — | — |
| Cache hit | — | — | `Cached:` line, then cached symbols (scope code) or pinned first (scope all) | — | — |

## Accessibility & responsiveness
- **Keyboard & focus**: not applicable — non-interactive output.
- **Semantics & contrast**: meaning never rides on color alone; layer,
  ids and notes are words. Color follows the CLI's existing `--color`
  handling and is off in JSON and in MCP results.
- **Layout bounds**: lines are not wrapped or truncated to the terminal
  width; excerpts are cut at 200 characters so a hit stays at most a few
  lines.

## Copy & feedback
- **Labels & actions**: header and hit lines as above; the layer tags are
  exactly `code`, `docs`, `memory`.
- **Notes** (each printed as `Note: TEXT`):
  - hybrid fallback — `vector ranking unavailable (backend BACKEND:
    REASON); results are keyword only.`
  - hash backend — `the hash embedder's vectors reflect token overlap
    only; configure an embedding backend for meaning search (see cairn
    doctor).`
  - semantic mode with docs in scope — `generated pages have no vectors
    and were not searched in semantic mode.`
  - unavailable layer — `LAYER layer unavailable: REASON.` (LAYER is
    `code`, `docs` or `memory`; for one document store, `docs layer
    partly unavailable (STORE): REASON.`)
  - unavailable store with `--all-stores` — `store WORKSPACE_PATH not
    searched: REASON.`
- **Validation & errors** (CLI prints `Error: ` before each and exits 2
  unless noted; MCP returns the text as an error result, with `limit`,
  `threshold`, `all_stores`, … in place of the flags). On the CLI a
  malformed `--mode`, `--scope`, `--limit` or `--threshold` value is
  refused by the argument parser in its standard form, which names the
  flag and its possible values or range, exit 2; over MCP the same cases
  return these messages:
  - `limit must be an integer from 1 to 1000, got VALUE`
  - `threshold must be a finite number from 0.0 to 1.0, got VALUE`
  - `mode must be one of hybrid, semantic, keyword, got VALUE`
  - `scope must be one of code, docs, memory, all, got VALUE`
  Both surfaces:
  - `query must not be empty`
  - `--all-stores searches code only; add --scope code`
  - `FLAG applies to --scope memory only` (FLAG is `--tier`, `--as-of` or
    `--include-superseded`)
  - `FLAG applies to --scope code only` (FLAG is `--include-callers` or
    `--kind`)
  - `--tier must be one of raw, drafts, tribal, archived, pending, got
    VALUE`
  - `--as-of must be an ISO-8601 date, got VALUE`
  - semantic mode, query not embeddable — `semantic mode needs query
    vectors: backend BACKEND: REASON; use --mode hybrid or keyword, or run
    cairn doctor`
  - `No stores are registered.` / `No store could be searched.` /
    `REGISTRY_PATH is not a parseable workspace registry (DETAIL)` (with
    `--all-stores`, exit 1)
- **Destructive confirmations**: none — search writes no user data (only
  telemetry and route-cache reuse counts, as today).
