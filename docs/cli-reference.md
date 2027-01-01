# CLI Reference

← [README](../README.md)

Read this when MCP tools aren't available or you're scripting cairn. Every
command runs through the `cairn` entry point. Pass `--db` / `--workspace`
explicitly in scripts — `CAIRN_HOME` and friends are read at process start,
not per call. No read command creates a store: on a missing store every read
— `def`/`callers`/`search`/`impact`/`tree`/`grep`, the
`knowledge` and `memory` reads,
`import-scip` — exits 1 with `error: no graph DB at … — run \`cairn index\` first`;
`status` and `metrics` say `error: store not found at … — run \`cairn index\` first`,
`closure` reports that it cannot open the store, and `doctor`
reports it as a failing check. A file that is SQLite but not a cairn store
is refused with `cannot open …`. The writers open under the build lock
instead.

One engine serves every install channel: the `cairn` binary (PyPI
`cairn-intel`, `scripts/install.sh`, `cargo binstall`, `cargo install`, release
tarball) is the whole surface below.
`cairn --help` and `cairn <command> --help` are authoritative.

Machine contracts (`config --json`/`--db`/`--mcp-config` shapes, stdout-pure
JSON modes, exit codes) are pinned by the frozen CLI goldens under
`rust/golden/cli/`.

## Output

Text output has one look: bold headings, aligned columns and short status
lines, without frames or box drawing. Colour and bold mark only headings,
table headers, status signs (`✓`, `!`, `✗`), message prefixes and the
picker's marks and key line.

- **Streams.** Errors, warnings and hints go to stderr and start with
  `error:`, `warning:` or `hint:`. An answer that only says that nothing was
  found has no prefix.
- **Width.** A positive `COLUMNS`, else the terminal width when stdout is a
  terminal. Without either, as in a pipe, no line break is added. `--help` is
  then wrapped at 100.
- **Pipes.** Piped text has the same layout as in a terminal of that width,
  without colour unless it is forced.

## Build & lifecycle

| Command | Purpose |
|---|---|
| `cairn init [--with-hooks] [--no-build]` | register the workspace and run a first build; `--with-hooks` also installs the cairn git hooks (see [hooks](#cairn-hooks)) |
| `cairn index [--repo R] [--with-closure] [--workspace W] [--db D]` | full rebuild, shown step by step and ending with route and link counts; `--repo` rebuilds one repository (see [below](#cairn-index)) |
| `cairn sync [--file P] [--diff-ref A..B] [--repo R] [--workspace W] [--db D] [--knowledge PATH] [--no-decay]` | re-index only what changed (see [below](#cairn-sync)) |
| `cairn census [--workspace W] [--yes]` | preview of what an index would cover, with suggested excludes; creates no index and registers nothing (see [below](#cairn-census)) |
| `cairn checkpoint` | checkpoint the WAL into the main file |
| `cairn config` | show effective configuration (`--json` emits `cairn_home`/`workspace`/`db`/`knowledge` plus a `scip` object (`indexes`/`generated`/`commands`) as one JSON document — read-only, registers nothing; `--db` prints only the DB path; `--mcp-config` prints the agent registration snippet; `--list` lists registered workspaces) |
| `cairn uninstall` | remove cairn: agent wiring, hooks, graph store, and the binary (`--agents-only` / `--hooks-only` / `--graph-only` / `--package-only` narrow it; `--full` removes the whole `~/.cairn` after refusing an unsafe or foreign `CAIRN_HOME` — a symlink, a filesystem root, `$HOME`, unrecognized entries — and unsafe `CAIRN_DB`/`CAIRN_KNOWLEDGE`; it stops every managed daemon before deleting and exits 1 on any failure; `--dry-run` previews) |

`init` (when it builds), `index`, `sync` and the refresh
before a query also update the [links of entries](#the-knowledge-graph). They
print nothing new when that goes well; a failure is a warning and leaves the
index and the exit code as they are.

### `cairn index`

`cairn index` rebuilds the whole index and never prompts. It prints six steps,
each with its result and time: census, parsing, resolving names, SCIP links,
linking routes and implementations, saving. A full index is built beside the old
one and swapped in under the build lock.

```text
Indexing /work/shop
  Census          33 files (33 typescript), 0.0s
  Parse           33 files, 0.0s
  Resolve names   0.0s
  SCIP links      none configured, 0.0s
  Link routes     7 routes, 14 inferred links, 0.0s
  Save index      0.0s
```

The heading appears at once and each line when its step ends, also when piped.
The last lines are `✓ Indexed N files in Ts` and the counts. A step that fails
prints `✗ NAME failed`, and `error:` on stderr gives the cause.

- **SCIP step.** It shows `none configured`, the number of links, or why the
  SCIP index was not used, such as `not used: index file missing and
  CAIRN_SCIP_COMMANDS not set, name matches kept`.
- **`--with-closure`.** A step `Closure`, with `N edges`, comes before
  `Save index`: the closure is built in the new index before the swap. If it
  fails, the old index stays and the exit code is 1. An index that loses a
  closure says to run `cairn index --with-closure`.
- **`--repo R`.** Rebuilds only R, in the live index, and leaves the other
  repositories as they are. Routes and inferred links are worked out again for
  the whole index, and calls from other repositories into R are resolved again.
  With `--with-closure` the closure of the whole index is built afterwards. An
  unknown R exits 1 and names the known ones. A repository without source files exits 0 and keeps the rows it had;
  `cairn sync` removes them. A run that was stopped part way is reported by
  `cairn doctor`, which says to run `cairn index --repo R`. The workspace is
  not registered.
- **SCIP indexers need an opt-in.** `index` and `init` use an index
  file that exists. They start an indexer only while `CAIRN_SCIP_COMMANDS` is
  set to any non-empty value, because an indexer can run code of the
  repository. This holds for the known indexers, such as `scip-typescript`,
  and for `scip.commands`. Without it, a missing index is skipped, an old one
  under `scip.generated` is used as it is, and a line on stderr says so.
- **Counts.** The summary counts what the whole index holds, also with
  `--repo`. It lists routes, inferred links, and exact, ambiguous and unresolved
  links. Inferred links are counted apart: they are not in the edge total or the
  exact percentage, and their calls stay in the unresolved count. `index` and
  `cairn status` count calls and references only.
- **Store.** Without `--db` it writes to the current workspace's store. So
  `cairn index --workspace OTHER` replaces the current workspace's index with
  the one of OTHER and does not register OTHER. Run it inside OTHER, or pass
  `--db`.
- **Registration.** The workspace is registered when the index is its own
  store in the cairn home, except with `--repo`.
- **Vectors.** Code gets none. A full build (`index`, `init`) over an
  index that holds code vectors drops them, prints one line on stderr and keeps
  the vectors of documents, knowledge and memories. A failed build leaves the
  old index as it was.

  ```text
  warning: dropped the code vectors of the old index; code search skips them.
  ```

- **Exit codes.** 0 on success, also when some files fail to parse (they are
  counted as `not parsed`). 1 with one `error:` line when there are no source
  files, when a `cairn.json` is invalid, or when another build holds the lock;
  the existing index then stays as it was. 2 on wrong options.

### `cairn census`

`cairn census` shows what `cairn index` would cover:

- files per language, and skipped files per reason;
- test files, which are indexed and marked as tests;
- fixtures: files under a directory named `fixtures`, `__fixtures__` or
  `testdata`;
- generated files: under a directory named `generated` or `__generated__`,
  with `.generated.` or `.gen.` in the name, or with `@generated` or `DO NOT
  EDIT` in a comment in the first five lines;
- per language, whether a SCIP index is configured and present, and whether
  its indexer is installed. Census never runs an indexer.

It then suggests excludes for generated and fixture paths that `exclude` or
`include` does not already cover. A directory is suggested only when every
indexable file in it is generated or a fixture. A test file is never suggested,
and neither is a directory that holds one. Census then looks inside: a
subdirectory that holds no test file can still be suggested as a whole, and the
other generated or fixture files are suggested one by one.

- In a terminal, census names the `cairn.json` files to change and asks; the
  default answer is no. `--yes` writes without asking. When its input or its
  output is not a terminal and `--yes` is absent, it does not ask, writes
  nothing and exits 0.
- It only adds entries to `exclude`. Other keys, values and their order stay.
  In a workspace with several repositories, each entry goes to the
  `cairn.json` of its own repository.
- New excludes reach files that are already indexed only after `cairn index`.
  `cairn sync` keeps those files.
- An invalid `cairn.json`, one that is a symbolic link, or a failed write
  prints one `error:` line, exits 1 and leaves the file unchanged. No source
  files is not an error: exit 0.

### `cairn sync`

`cairn sync` re-indexes what changed and leaves the rest of the index alone. It
gives the same graph as a fresh `cairn index` of those files.

| Form | What is re-indexed |
|---|---|
| `sync` | every file whose size or content differs from the index, new files, deleted files and files that a stopped run left unfinished |
| `sync --repo R` | the same, in R only; an unknown R exits 1 |
| `sync --diff-ref A..B` (or `A...B`, or one ref) | only the files git names for the range; a repository that lacks an end of the range is skipped with a warning, and when all lack it the exit code is 1. With `--repo R`, R only; a workspace that is one repository takes any R here, so installed git hooks keep working after the folder is renamed and in a linked worktree |
| `sync --file P` | only P; a path outside the workspace prints nothing and exits 0 (with `--repo R`, a path outside R is an error, exit 1), and an excluded file prints `! Skipped (excluded) …`. It cannot be combined with `--diff-ref`, `--no-decay` or `--knowledge` (usage error, exit 2) |

After re-indexing, `sync` does the follow-up work:

| Work | `sync`, `--repo`, `--diff-ref` | `--file` |
|---|---|---|
| archive stale memories: `raw` after 7 days, `tribal` after 90 (counted from the last recall) | yes, also when no file changed; not with `--no-decay` | no |
| render the skills of [confirmed flows](#cairn-story) again | yes, also when no file changed | for the flows that touch P |
| rebuild the closure, when the index has one and a file changed | yes | no |
| update the [links of entries](#the-knowledge-graph) | yes, after the archiving | yes |

- **Output.** `✓ No changes detected. Graph is up to date.`, or a progress line
  and `✓ Synced: N reindexed, M deleted`, or `! Synced with K errors: …` with up
  to five errors listed under it. With `--file`, one line about that file, and
  its errors are `error:` lines on stderr.
- **Exit codes.** 0 when done or nothing to do. 1 when a file failed, the index
  is locked or cannot be opened, the workspace has no repository (not with
  `--file`, which then prints nothing and exits 0), the range resolves in none
  of them, or R is unknown. 2 on wrong options.
- **Limits.** It uses existing SCIP index files but never starts an indexer,
  keeps files that a new `exclude` covers, and does not add routes or inferred
  links to an [older index](#inferred-links). It creates no vectors and contacts
  no embedding server. An unchanged file that only had to be parsed again and
  could not be read is reported once, waits without a further message, and is
  finished by the first `sync` that can read it.
- `--knowledge` and `--db` choose the [knowledge folder](#the-knowledge-folder).
- The cairn git hooks (see [below](#cairn-hooks)) call `sync --diff-ref` with
  the committed or checked-out range.

## Query

The graph read commands accept `--refresh` (reindex drifted files before
answering) and `--no-refresh` (answer from the current graph); the two flags
conflict and passing both is a usage error (exit 2).

| Command | Purpose |
|---|---|
| `cairn def <symbol>` | find a definition (row count capped, with a `warning:` naming the cap when truncating) |
| `cairn import-scip <file> [--with-closure]` | import an external SCIP index as an edges-only overlay (`--with-closure` also rebuilds the transitive closure, skipped by default); a call that gets an exact link this way loses its [inferred links](#inferred-links) |
| `cairn callers <symbol>` | who calls this — bare and qualified names resolve through the shared definition ladder (exact > qualified > substring); when there are neither precise rows nor inferred links it shows the name matches instead, exits 0 when anything is found and FAILURE only when nothing matches (a `warning:` marks the name matches and the result cap); text rows carry `[edge_kind resolution]`; `--strict` leaves out callers pinned on name uniqueness alone (`resolution_basis` `same_repo` / `global`), never shows name matches, and needs a full `cairn index` since that column exists (an incremental `cairn sync` fills only the edges it re-resolves); calls through an interface or abstract class follow in an [Inferred section](#inferred-links) |
| `cairn callees <symbol>` | what this calls (same ladder resolution and row labels as `callers`, and the same name matches when nothing precise is found) |
| `cairn search <query>` | code, documents and memories as one ranked list; code is found by words, documents and memories by words and meaning (`--mode hybrid\|semantic\|keyword`, `--scope code\|docs\|memory\|all`, `--limit` 1-1000 default 20, `--threshold` 0.0-1.0 default 0.3, `--no-cache`, `--json`, `--db`, `--knowledge`; `--include-callers` and `--kind` with `--scope code`; `--tier`, `--as-of`, `--include-superseded` with `--scope memory`); no hit exits 1, a bad flag exits 2 — see [below](#cairn-search) |
| `cairn impact <symbol>` | what breaks if changed (`--strict` skips edges pinned on name uniqueness alone, as in `callers`) — same traversal and cross-repo dependents section as the MCP tool (`cross_repo` in `--json`, honoring `CAIRN_REPO_NAMESPACES`); a symbol with no exact/qualified definition is seeded from its substring matches (the `seeds` list in `--json`, a `warning:` in text) and truncation prints the cap it hit; test symbols are hidden (a `Tests excluded: N` line, `tests_excluded` in `--json`) unless `--include-tests`, and a result above 100 non-test symbols lists 5 rows per depth instead of 20 (`--json` keeps the full list); symbols reached only through an interface or abstract class follow in an [Inferred section](#inferred-links); the documents and decisions linked to the symbol or its file end the answer under [Knowledge](#knowledge-in-impact-and-explore) |
| `cairn impact --diff` | what your git changes reach (see [below](#cairn-impact---diff)) |
| `cairn map` | deterministic repository orientation map |
| `cairn grep <pattern>` | span-grouped search over indexed files |
| `cairn rationale` | `NOTE:`/`WHY:`/`HACK:` marker-comment records for a symbol or file (see [below](#cairn-rationale)) |
| `cairn deps <repo>` | cross-repo dependency map (`--json` names unindexed repos in `unknown_repos`, and text prints `error: unknown repo '<name>'` on stderr) |
| `cairn tree <path>` | file/module symbol tree |
| `cairn path --from <pattern> --to <pattern>` | shortest structural path between symbols (`--max-depth` caps the walk in edges; `--limit` caps printed paths and must be ≥ 1; patterns are case-insensitive substrings of a symbol or qualified name) |
| `cairn context <file>` | what is written about a file: the documents and decisions linked to it or to its symbols (the [Knowledge](#knowledge-in-impact-and-explore) list of `impact`), then one memory; exits 1 when there is neither |
| `cairn story [TEXT] [--file <path>] [--confirm] [--no-cache] [--no-terms]` / `cairn story --recheck [FLOW] [--all]` | map a user story to its flow: entry candidates, numbered steps with `file:line`, a Mermaid diagram, and a gap report per acceptance criterion; `--confirm` stores the flow so matching stories answer from it and renders it as a skill; `--no-terms` ignores the workspace's business terms; `--recheck` re-runs confirmed flows against the current code (see [below](#cairn-story)) |

### Inferred links

When TypeScript or JavaScript code calls a method through an interface or an
abstract class, cairn cannot know which implementation runs. It stores one
inferred link per method that may run (see
[indexing.md](indexing.md#declared-types-routes-and-inferred-links)).
`callers` and `impact` show these links after the precise rows, never among
them:

```text
$ cairn callers save
src/orders/orders.service.spec.ts:12  class InMemoryOrderRepo  (shop)  [contains exact]
src/orders/sql-order.repo.ts:14  class SqlOrderRepo  (shop)  [contains exact]

Inferred (2), calls through an interface or abstract class:
  src/orders/orders.service.ts:17  method create  (shop)  -> SqlOrderRepo.save
      via OrderRepo, implemented by SqlOrderRepo
  src/orders/orders.service.ts:17  method create  (shop)  -> InMemoryOrderRepo.save  [test]
      via OrderRepo, implemented by InMemoryOrderRepo
```

- **Length.** The heading gives the full count. Text shows at most 20 rows,
  test implementations last, and then says how many are left out. JSON is not
  cut. Without inferred links there is no section.
- **`impact`.** The section lists every symbol that reaches the target only
  through at least one inferred link, with its depth, including further
  callers of an inferred caller. `Total impacted` counts precise symbols only.
  Hidden test symbols are counted (`--include-tests` lists them). When a walk
  stops at the symbol cap, the heading reads `Inferred (at least N)` and JSON
  has `"truncated": true`. The section then leaves out symbols that a precise
  path may also reach.
- **Limit.** An index holds at most 200,000 inferred links, taken in order of
  repository, file path and line. Beyond that, `callers`, `impact` and `story`
  can miss implementations and do not say so. The commands that write the
  index do, on stderr: `index`, `init`, `sync` and
  `import-scip`. The refresh before a query is silent, and a `sync` without
  changes does not repeat the line.

  ```text
  warning: inferred links are missing: an index holds at most 200,000, in order of repository, file path and line.
  ```

- **Only inferred links.** `impact` prints `Total impacted: 0` and the
  section, and exits 0.
- **`--strict`.** It removes rows from the precise part; in `impact`, a
  removed symbol that an inferred link also reaches moves to the Inferred
  section.
- **`callers --json`** stays one list. Inferred rows come last with
  `"resolution": "inferred"`, a `target` and a `reason`, and `"test": true`
  for a test implementation. A script that wants precise callers must skip
  these rows.
- **`impact --json`** gains an `inferred` object, only when there are inferred
  links: `total`, `truncated`, `rows` (`symbol`, `file`, `line`, `repo`,
  `depth`, `target`, `reason`, and `test` for a test implementation), and
  `tests_excluded` when tests are hidden.

No other command follows or counts inferred links, except
[`cairn index`](#cairn-index) and [`cairn story`](#cairn-story), which mark
them.

**Older indexes.** An index written before this feature keeps working. When it
holds TypeScript or JavaScript code with an `implements` link, an abstract
class or a `@Controller` class, `sync` prints one `hint:` on stderr, and so do
`callers`, `impact` and `story` when the answer is about TypeScript or
JavaScript code:

```text
hint: this index has no routes or inferred links; run `cairn index`.
```

`cairn sync` does not add them. A full `cairn index` does.

### `cairn search`

`cairn search QUERY` ranks code, documents and memories in one list. Code is
found by words; documents and memories are found by words and by meaning. The
MCP equivalent is `search` with the same options spelled as parameters
([mcp-tools.md](mcp-tools.md#search)).

| Option | Default | Meaning |
|---|---|---|
| `--mode hybrid\|semantic\|keyword` | `hybrid` | `hybrid`: code by [word search](#word-search); documents and memories by words and meaning, their keyword (BM25 / FTS5) and vector rankings fused by reciprocal rank fusion (k = 60). `semantic`: documents and memories by meaning; code has no semantic search. `keyword`: words only, with `*` wildcards on code names |
| `--scope code\|docs\|memory\|all` | `all` | the layers searched: `code` the store's symbols; `docs` imported document passages and knowledge documents; `memory` memories; `all` every layer |
| `--limit N` | 20 | most hits in the whole list, an integer from 1 to 1000 |
| `--threshold F` | 0.3 | similarity a docs vector hit must reach, a finite number from 0.0 to 1.0; accepted and without effect on code and in `keyword` mode, and memories keep their own cutoff |
| `--no-cache` | off | search afresh even when an accepted path matches the query |
| `--include-callers` | off | attach each code hit's own callers and callees (precise edges, at most 5 each); only with `--scope code` |
| `--kind KIND` | none | keep only code hits of this symbol kind (`function`, `class`, `method`, …); only with `--scope code` |
| `--tier TIER` | none | keep only memories of this tier: `raw`, `drafts`, `tribal`, `archived` or `pending` (drafts awaiting `cairn memory review` appear only for `--tier pending`); only with `--scope memory` |
| `--as-of DATE` | none | memories as they stood at an ISO-8601 date or date-time; only with `--scope memory` |
| `--include-superseded` | off | include superseded memory revisions; only with `--scope memory` |
| `--json` | off | print one JSON document on stdout (notes go into its `notes` list) |
| `--db PATH` | the resolved store | the store to search |
| `--knowledge PATH` | [the knowledge folder](#the-knowledge-folder) | the knowledge bundle searched for documents and memories |

- <a id="word-search"></a>**Word search.** The words of a query are matched one
  by one in symbol names, qualified names, file paths and doc comments. A word
  is a run of letters or digits, upper and lower case are equal, and a name is
  also split at `_` and where its case changes: "delete article" finds
  `deleteArticle` and `delete_article`. A symbol needs only one of the words;
  one that matches more of them, or rarer ones, ranks higher. A query of one
  word or name also finds what a name match finds. With `--scope code` symbols
  whose name or qualified name equals the query come first, before memory
  votes, and without an accepted path `hybrid` and `keyword` give the same hits
  in the same order. In `--json`, a hit of word search has `via` `keyword`.
- **Semantic mode and code.** `--mode semantic` with `--scope code` is a usage
  error (exit 2). `--include-callers` and `--kind` need
  `--scope code`, so semantic mode cannot go with them. With `--scope all` code is not searched and a note says so, also
  when nothing is found.
- **Embedding server.** Only documents, knowledge and memories use it. With
  `--scope code`, and by default in a workspace that holds none of the three,
  `search` contacts no server and prints no note about vectors.
- **Output.** A heading `N hits for "QUERY"` (`1 hit` for one), then one line
  per hit in rank order: the layer (`code`, `docs` or `memory`), the title, and
  where it is. A code hit ends with `file:line  (repo)`, a document or knowledge
  hit with its id, and a memory hit with its id and its state (tier,
  refs-verified fraction, stance). With `--include-callers`, `callers:` and
  `callees:` lines stay under their hit. Notes follow on stderr as `warning:`
  or `hint:` lines. Scores, excerpts, `via`, `boosted_by` and symbol ids are in
  `--json` only.

  ```text
  $ cairn search "save refund" --limit 4
  4 hits for "save refund"
  memory  decision "Stock goes back before the refund"  memory/tribal/stock-goes-back-before-the-refund-86f19f  (tribal, refs-verified=1.0)
  code    method orders.service.spec.InMemoryOrderRepo.save  src/orders/orders.service.spec.ts:4  (shop)
  code    method sql-order.repo.SqlOrderRepo.save  src/orders/sql-order.repo.ts:6  (shop)
  docs    Cancel rules  wiki/documents/cancel-rules
  ```

- **Ids.** The id printed for a document, knowledge or memory hit is the one the
  command that opens it takes: `cairn knowledge show` for the first two, the
  memory commands for the third. A passage hit prints its page id, with the
  heading path in its title, which MCP `wiki_read` takes with the page id. In
  `--json` every hit carries an id with a layer prefix, identical across runs
  for an unchanged item: `sym:` plus the symbol id, `doc:` plus the document
  page id, `#` and the passage index, `know:` for a knowledge document, `mem:`
  for a memory.
- **JSON.** Keys in order: `query`, `scope`, `mode`, `backend` (`null` when no
  vectors can be used: in `keyword` mode, with `--scope code`, and in the
  default search of a workspace without documents, knowledge and memories),
  `cached` (`null` or the accepted path's `tool`, `intent`,
  `match`, `confirmed`, `reused`, `since`), `hits` (each with `rank`,
  `layer`, `id`, `title`, `location`, `score`, `via`, `boosted_by`,
  `excerpt`, plus the layer's own fields) and `notes`.
- **Route cache.** In `hybrid` mode over `--scope code` or `all`, an accepted path (`cairn story --confirm`, MCP `record_memory`
  `type=flow` or `type=path`) whose concepts match the query answers
  first, behind a `Cached:` line: with `--scope code` its symbols are the
  answer; with `--scope all` they are pinned at the top and the other
  layers are still searched. `semantic` and `keyword` mode,
  and `--scope docs`/`memory` never consult it.
- **Memory re-ranking.** With code in scope, the
  latest revision of each `tribal` memory that matches the query and whose
  every file and symbol reference still resolves votes for the code hits it
  references, as one more fused list at half weight; a `tentative` memory's
  vote counts half, and `contested`, superseded and non-tribal memories
  never vote. With `--scope code` a memory matches the query by words only.
  Votes only re-order hits the search already found, and `boosted_by` in
  `--json` names the memories behind each lifted hit.
- **Fallbacks.** A query that cannot be embedded makes `hybrid` answer
  documents and memories from the keyword rankings with a note naming the
  backend and the reason, and makes `semantic` fail (exit 1), as does a
  `semantic` search with no vectors. Under the hash embedder a note says its
  vectors reflect token overlap only. A layer
  that cannot be searched is named in a note while the rest still answer.
- **Exit codes.** 0 with at least one hit. 1 with none — stderr `No results
  for 'QUERY'.` and, with `--json`, the document with an empty `hits` list
  — and 1 on a missing store or a failed `semantic` embedding. 2 on a usage
  error: an empty query, an unknown mode or scope, `--mode semantic` with
  `--scope code`, a limit or threshold out of range, a memory-only or
  code-only option with another scope, an unknown tier or an unparsable date
  (no JSON is printed).

### `cairn story`

`cairn story` takes story text (an argument, `--file <path>`, or stdin with
`-`) and returns the flow that implements it, deterministically and offline.
A `#` heading or the first line is the title; acceptance criteria are the list
items under an "Acceptance criteria" heading or `AC<n>:` lines anywhere.

1. **Entry.** Every route registration (`router.<verb>("/path", ...handlers)`,
   read from unresolved verb calls whose first argument is a `/` path), every
   NestJS route the index holds (`POST /orders/bulk -> create`) and
   the functions whose names best match the story are scored: story concepts
   (title x3, the "I want" clause x2, the rest x0.5) weighted by idf over
   symbol names, matched against the route path and handler names (x2) and
   the names in a shallow trace (BM25-saturated), plus a bonus when the
   route verb fits the title's action. A function something else calls
   scores half. The top candidate is traced; `--entry <name or label>` or
   `--entry-id <id>` picks another, and `--candidates N` lists N others.
   When the index holds more than 200 NestJS routes, only the 200 whose
   method, path and handler name fit the story best are traced and scored. A
   route that fits only by what it calls can then be missing from the
   candidates, and the report does not say so; `--entry` and `--entry-id`
   reach every route. `router.<verb>` registrations have no such limit.
2. **Flow.** A route is step 1 (at its registration line), then each
   handler in order: middleware first, expanded only when its callees touch a
   story term, then the final handler traced over precise call edges in
   call-site order (`trace_flow`). Helpers (called from 3+ sites and calling
   only helpers) are collapsed into one line. Unresolved calls from the steps
   are listed as the places the flow leaves the repo.
   A call through an interface or abstract class leads to each
   implementation. Such a step ends with `inferred via OrderRepo, implemented
   by SqlOrderRepo`, and every step below it ends with `inferred`. A test
   implementation comes last, is marked `[test]` and is not followed.
   When a depth or size limit keeps implementations out, a line under the
   steps says that implementations may be missing. The call then stays in the
   list of places where the flow leaves the repo, marked `implementations not
   shown`. An interface call in middleware that is not expanded is marked the
   same way.
3. **Criteria.** Each criterion's concepts are matched against windows of
   one to three source lines of the traced steps (bodies, without the
   signature line). A concept is *key* when the code vocabulary has it and it
   is not a title word, a generic word (in more than 20% of symbol names) or a
   CRUD/presentation verb; an *anchor* is a key concept no other criterion
   of the story shares. `found`: one window covers half the criterion's
   weighted concepts, including an anchor when the code knows one.
   `not_found`: no window holds a key concept, the anchors only ever appear
   without the criterion's other concepts, or the criterion names a concept
   cairn recognizes (such as *forbidden* or *yourself*) that nothing in the
   code has. Anything else is `unclear`.

Text output is the default; `--json` prints compact JSON with `entry`,
`candidates` (each with an `id` for `--entry-id`), `steps`, `helpers`,
`exits`, `criteria` (`status` plus `evidence` step, symbol, file, line and
text, and the `missing` terms) and `mermaid`. Inferred steps, exits and
criteria carry `"inferred": true`; a step also has its `reason`, and `test` for
a test implementation. Helpers that only inferred steps call are listed in
`inferred_helpers`, not in `helpers`; the text marks them `(inferred)`. When
implementations were left out, the story and each such exit carry
`"implementations_missing": true`. These keys are absent when they do not apply.
An answer from a confirmed flow has the key on the story only.
A criterion met only through an inferred step reads `found (inferred)`. Exit 1
when no entry matches.
The MCP equivalent is `trace_flow` with a `story` argument.

**Confirmed flows.** `--confirm` stores the traced flow as a `path` memory
(`memory/tribal/path-<title>-<id>.md` in the knowledge bundle: the store's
`.knowledge`, or `--knowledge <dir>`). It records the story's weighted
concepts, the entry label and each step's symbol, file, role and line, and
names every step symbol and file in backticks in its body, so
`cairn memory` validation and successor lookup see it like any memory.
Confirming a flow again for the same entry supersedes the earlier path and
carries its confirmation and reuse counts. The MCP equivalent is
`record_memory` with `type=flow` and the story text as `body`.

Before ranking entries, `cairn story` looks for a confirmed flow whose
concepts match the story (idf-weighted cosine of at least 0.8, ranked with a
small bonus per confirmation and reuse) and whose step symbols all still
resolve in the same files. A match answers directly: the entry is marked
`[cached; ...]` and a `Cached:` line names the memory, the match, the
confirmation and reuse counts and the date (JSON: `cached`); the steps are
located afresh, the criteria are judged against the current source, and the
candidate, helper and exit lists are left out. When implementations were not
part of the flow at the time it was confirmed, because of a limit or because
middleware was not expanded, a line under the steps says that implementations
may be missing (JSON: `"implementations_missing": true`); `--no-cache` lists
the calls whose implementations are still left out. Flows confirmed by an
earlier version do not carry this fact. A plain `--confirm` saves the stored flow again; confirm with
`--no-cache --confirm` to trace the flow afresh and record it. Each hit adds a
`memory_refs` row (reuse, and freshness for `cairn memory decay`). A
confirmed flow whose symbol was renamed, moved or removed expires: its
`valid_until` is set (with `successor_symbol` when exactly one successor
is found) and the story is searched afresh. `--no-cache` always searches;
`--entry` and `--entry-id` bypass the cache. Under `CAIRN_READ_ONLY` a hit
is not counted, nothing expires, and `--confirm` is refused. JSON output
of `--confirm` adds `confirmed` (memory id, confirmations, superseded id,
step count, and the flow-skill report lines as `skills`).

**Business terms.** `cairn term add <name> --code <word> [--alias <phrase>]...
[--meaning <text>]` records that people say one word where the code uses
another, as `terms/<slug>.md` in the knowledge bundle. The story's text, and
the `explore` and `search` queries matched against accepted paths, then read
the name and its aliases as the code word; plurals match, the longest phrase
wins, and code is never reworded. The report names what it applied
(`Terms used: bulletin = article`, JSON `terms_used`), and stored flows are
compared by their original story text, so a new term applies to them too. A
name or alias another term already has is refused; if hand-edited files make
two terms claim one phrase, that phrase is left as written. `--no-terms`
runs the story without them. `cairn term list [--json]` and
`cairn term remove <name>` manage them.

`cairn search` and MCP `explore` use the terms for code: besides the
query as typed they try the reworded query, its words run together
(`delete bulletin` finds `deleteArticle`) and each code word, names covering
more of the query first, and add `Terms used` to the answer (`search` prints it
as a `hint:` on stderr). Documents and
memories are still searched for the words as typed. A wildcard pattern or a
query that already names a symbol is left alone. A query of up to three plain words that nothing matches, in
`search` by keyword or in `explore`, gets the `cairn term add` command to
run once the user confirms the code's word. The `pre_search` hook names the
code word when an agent greps for a known term.

`Words not in the code` (JSON `unknown_words`) lists words of the title, the
"I want" clause and the criteria that no symbol name or traced line contains:
a term to add, a feature that is missing, or plain prose.

**Stored stories and recheck.** A confirmed flow also stores the story
text, each criterion's verdict, a hash per step over its evidence lines and
a fingerprint of them all. `cairn story --recheck [FLOW]` (a memory id,
slug, skill name or title fragment; none or `--all` for every confirmed
flow) re-runs each stored story from its entry and prints one health line —
`unchanged`, `changed` (code inside the steps changed), `drifted` (steps
added or removed, or a criterion found at confirmation is no longer found)
or `broken` (a step no longer resolves) — with the missing, changed, new
and removed steps, new gaps and criteria now found. A flow confirmed with
another `--max-depth` than the default 8 keeps that depth, and the recheck uses
it; a `--max-depth` other than 8 on the recheck itself wins. A flow confirmed by
an earlier version has no stored depth: give the depth on the recheck, or
confirm the flow again with `--no-cache --confirm` and that depth. A flow
confirmed without all implementations gets a line that says so, and
`"implementations_missing": true` in JSON; this does not change its health.
The command exits 1 when a flow drifted or broke; `--json` prints
`{flows: [...]}`.

**Flow skills.** Each confirmed flow renders to
`.agents/skills/cairn-flow-<slug>/SKILL.md`: a description naming the
capability, the Mermaid diagram, numbered steps linked to `file:line`, the
business rules with their evidence, and the story. When implementations were
not part of the flow at the time it was confirmed, an `Incomplete` section says
so and how to get the current flow. The skill carries the
`cairn-version` stamp, is recorded in `.agents/.cairn-manifest.json` (owner
`flows`) and is linked into `.claude/`, `.factory/` and `.zcode/` skill
folders where cairn is installed. `cairn story --confirm`, MCP
`record_memory` with `type=flow`, `cairn index` and `cairn sync` (and
`sync --file`, which the post-edit hook runs, for flows with a step in that
file) re-render a skill when its fingerprint changes. A flow that can no
longer be re-derived keeps its skill, marked stale in its description and
body, and `cairn doctor` warns through a `flow_skills` check.

### `cairn impact --diff`

The reverse-dependency radius of a git diff. `cairn impact SYMBOL` shows what
breaks if a symbol changes; `cairn impact` with neither exits 2 and says so.

- Default comparison: working tree versus `HEAD`.
- `--base <ref>` compares `HEAD` with the merge base of `<ref>` and `HEAD`.
- `--format text|markdown|mermaid|json` selects the renderer; text is the
  default. `--json` is `--format json`, and giving both is a usage error.
  `--output <file>` writes the rendered result instead of stdout.
- `--db`, `--refresh` and `--no-refresh` work as for the other graph reads.
- `SYMBOL`, `--depth`, `--strict` and `--include-tests` cannot go with
  `--diff`, and `--base`, `--format` and `--output` need it (usage errors,
  exit 2).
- Traversal is precise.
- An empty radius exits 0 and states that there are no dependents.
- An unknown `--base` ref exits 1, names the ref, and recommends fetching full
  history with CI fetch-depth guidance. A workspace without a git repository or
  without an index exits 1 too.

### `cairn map`

- Groups directory clusters per repository with file, symbol, and edge counts;
  ranks hubs by incoming edges and reports workspace hotspots.
- `--json` emits the canonical machine shape. Text is the default.
- `--max-clusters`, `--max-hubs`, and `--max-hotspots` cap their arrays and
  every cap reports how many entries were dropped, including zero.

### `cairn grep <pattern>`

- Searches indexed files and groups hits by their innermost enclosing symbol;
  hits outside symbol spans form a file-level group.
- Groups rank by incoming edge count, then path, qualified name, and first hit.
- `-i` ignores case, `--fixed` treats the pattern literally, and `--in
  <path-prefix>` restricts repository-relative paths.
- `--max-hits` caps returned hits; dropped hit and group counts are always
  reported, and unreadable files are counted.
- Only an `invalid pattern` error is a usage error (exit 2); any other
  failing scan is a command error (exit 1).

### `cairn rationale`

- Lists rationale records: comments whose text begins `NOTE:`, `WHY:`, or
  `HACK:` (after the comment opener and optional whitespace), extracted
  during `cairn index` in every language with a mapped comment node type.
  One record per comment; continuation lines fold into the text. Docstrings
  never produce records, and `TODO:`/`FIXME:` are out of scope.
- Target: `--symbol <name>` or `--file <path>`. Records print one per line,
  ordered by line, with kind tags (`note`/`why`/`hack`). `--db` selects the
  store; `--json` emits machine-readable rows.
- Attribution: a record belongs to the innermost enclosing callable or type
  whose span contains its line; otherwise it is file-level. A marker
  directly above a definition falls outside that symbol's span and is
  file-attributed.
- `cairn sync` deletes and re-derives each reindexed file's rationale rows
  in the same transaction as its symbols, so removed markers never linger.
- MCP `explore` output includes a `=== Rationale (N) ===` section (after
  Tribal memory) when any matched symbol has rationale records, and omits
  it otherwise; the MCP tool count is unchanged.

## Embeddings

Vectors exist for imported document passages, knowledge documents and memories
only. Code is never embedded: `search` and `explore` find it by
[word search](#word-search).

| Command | Purpose |
|---|---|
| `cairn embed [--db D] [--knowledge PATH] [--batch-size N] [--no-reap] [--download-model]` | create the missing or outdated vectors of documents, knowledge and memories with the configured backend; imported documents are read from their stored pages. `--knowledge` names the knowledge folder, as in `memory embed`; `--no-reap` keeps the vectors whose document, knowledge or memory file is gone; `--download-model` fetches the native bge-m3 weights and exits (`local-embed` feature builds only, erroring with the feature hint otherwise). Each write batch takes the store's build lock, refusing on contention instead of racing a build |

- **Report.** One count per corpus of texts embedded, up to date and failed
  (documents are counted in passages), and the number of removed vectors of
  deleted files. With `--db` and without `--knowledge`, a corpus without
  any file in the folder beside the store keeps its vectors, and a line says so,
  because its files may live elsewhere. A second run embeds nothing, except
  passages whose page changed during the first one, which has a row for them. `knowledge import`, `knowledge embed`
  and `memory embed` store the same vectors for their own corpus.
- **Exit codes.** 0 on success and when there is nothing to embed. 1 when the
  backend is unavailable, or when it fails during the run: finished vectors stay
  and the message says how many texts are left. A text the backend rejects
  counts as failed and does not stop the run or change the exit code.

The backend is `CAIRN_EMBED_BACKEND`: `local` (the default) or an explicit
`hash` resolves to the dep-free `hash-256-v1` embedder and `cairn embed` warns
that the vectors are token-overlap only; `native` embeds in-process with the
cached bge-m3 weights but needs a `local-embed` feature build (unavailable in
default builds, and a cold model cache falls back to hash); `omlx`, `ollama`,
or `server` + `CAIRN_EMBED_BASE_URL` embed through a local OpenAI-compatible
server (`CAIRN_EMBED_SERVER_MODEL`, default `bge-m3`; `CAIRN_EMBED_API_KEY`
optional). `CAIRN_RERANK`, `CAIRN_RERANK_MIN_MARGIN`, `CAIRN_FUSION`,
`CAIRN_ANN_BACKEND`, `CAIRN_CHUNK_VARIANT` and a `rerank_enabled` file in the
cairn home have no effect.

## Knowledge

Group: `cairn knowledge …`

### The knowledge folder

Every command uses one rule for the knowledge folder (the bundle) it reads and
writes: an explicit `--knowledge` wins, then `CAIRN_KNOWLEDGE`, then the
`.knowledge` beside `--db` when `--db` is given, then the resolved store's
folder. So `--db` alone also moves the folder, for commands without a
`--knowledge` option too.

| Subcommand | Purpose |
|---|---|
| `add` | store one document from `--body` or `--file` as knowledge |
| `import [PATH]` | import documents: markdown, PDF and DOCX (see [below](#cairn-knowledge-import)) |
| `related <entry>` | what an entry is linked to: entries and code (see [below](#cairn-knowledge-related)) |
| `suggest` / `review` | likely unlinked pairs for an agent, and the user's decision on its suggestions (see [below](#cairn-knowledge-suggest-and-review)) |
| `rebuild [--db D] [--knowledge PATH]` | repair command: compute the [links](#the-knowledge-graph) of all entries again. It prints `Rebuilt knowledge index: N docs, M edges (0 derived), K refs.`, a `warning:` for each name in `relates_to` that made no link, and one `ENTRY: NAME: REASON` line for each other such name |
| `islands` | list doc-graph islands (detached pair-units of knowledge documents), each reading ``not linked; see `cairn knowledge suggest` ``; `--json` keeps the keys `task_id` and `task_status`, always `null` |
| `chain <doc_id>` | the supersede chain containing a knowledge document, printed oldest → newest (any chain member may be the argument; every member appears exactly once); `--json` emits ordered members. Unknown ids exit non-zero with a named error |
| `show <id>` | print a knowledge document or an imported page (see [below](#cairn-knowledge-list-show-and-remove)) |
| `remove <id>` | delete a knowledge document or an imported page (see [below](#cairn-knowledge-list-show-and-remove)) |
| `list` | knowledge documents and imported pages (see [below](#cairn-knowledge-list-show-and-remove)) |
| `embed` / `export` | maintain the bundle (search its documents with `cairn search --scope docs`; `export --out` refuses a destination inside or containing the bundle and recreates symlinks it copies) |
| `impact <query>` | knowledge-to-graph bridge: matching docs with affected repos and their cross-repo dependencies |
| `status <doc_id> <new_status>` | lifecycle transitions |
| `workflow add|trace|sync` | workflow definitions and traces; `sync` takes a workflow ref or `--all` (not both — usage error) and `--dry-run` prints a `Sync preview …` with per-workflow `would sync` / `cannot sync` lines; `--all` exits 1 when nothing was synced |

### The knowledge graph

Imported documents, knowledge documents and memories are the **entries** of one
graph. An entry is linked to the entries, files, folders and symbols that its
text and fields name.

Entries are imported documents (`wiki/documents/`), knowledge documents and
workflows (`knowledge/`), memories in the tiers `raw`, `tribal` and
`archived` (confirmed flows and accepted answers included), and promoted
memories that an earlier version stored. Memories in `pending` or `drafts` are not in the graph until they
leave the tier. Terms and files that an earlier version generated are no
entries.

**What makes a link.** When one entry names a target in several ways, the link
takes, for each relation, the origin that comes first in this table.

| Source | Target | Origin shown as |
|---|---|---|
| `relates_to` in the frontmatter, by entry id or source file | entry | `declared`, or `accepted` for kind `inferred` |
| `memory_supersedes`, `memory_superseded_by` | memory | `revision` |
| steps of a confirmed flow, an accepted answer or a workflow | symbol in the named file | `step` |
| the field `resource` (`name#file` names a symbol in a file) | file, folder or symbol | `resource` |
| a markdown link in the body | entry, file or folder | `markdown link` |
| an entry id in the body | entry | `entry id` |
| a path between backticks | file or folder | `path` |
| a code name between backticks: `Name`, `name()`, `Type.method`, `Type::method` | symbol | `code name` |

- A name that fits several symbols, files or entries makes no link and is
  reported; `related` and `rebuild` show it. A missing entry named by id, by a
  relative markdown link or in `relates_to` is reported too.
- A code name or path that matches nothing makes no link and is not reported.
  The link appears with the first update after the target exists.
- A single word of lower-case letters and digits between backticks, such as
  `done`, links only with `()` or a qualifier.
- A path is an exact indexed path, `repository/path`, or a unique ending that
  starts at a folder name. A line or line range after it is ignored.
- A relative markdown link is resolved from the folder of the entry's source
  file. Web addresses and images make no link. Documents stored by
  `import --type` record no source file, so a link to their original file is
  reported as missing.
- Text in fenced code blocks, shared tags and affected repositories or modules
  make no link.

**Updates.** There is no separate step. Commands and MCP tools that add,
replace, move, remove or re-status an entry update the links, and so do
accepting a suggestion and `init` (when it builds), `index`, `sync` and the
refresh before a query. A file edited, added or deleted by hand is picked up by
the next `index` or `sync`, also when no code changed. A store without links gets them from the
first of these events, or from the first `impact`, `explore`, `related` or
`suggest` that may write to it. Under `CAIRN_READ_ONLY` nothing is updated.
When an update fails, the entry or the index stays written, a `warning:` says
that the links are out of date, the exit code does not change, and the next update
repairs them.

**Rewrites.** Accepted links stay when a document is imported or added again,
ingested again or a workflow is synced. A new or merged memory takes the
accepted links of the memories it replaces. When a memory moves to a new id, its
links move with it; text that names the old id is reported as missing.

**Where links show.** `impact` (CLI and MCP `impact_analysis`) and the MCP tool
`explore` have a part **Knowledge** (see [below](#knowledge-in-impact-and-explore));
`related` shows everything about one entry. The dashboard's knowledge graph
draws the links between the knowledge documents and memories it shows, and a
document's page lists its related knowledge documents and code.

### Knowledge in `impact` and `explore`

```text
Knowledge (2):
  Cancel rules  [document]
      wiki/documents/cancel-rules  names cancelOrder (code name)
  Stock goes back before the refund  [memory, decision]
      memory/tribal/stock-goes-back-3f0c1a  about src/orders.ts (resource)
```

- It lists current entries (not archived, replaced or expired, and no `raw`
  memory) linked to the symbol (`names`) or to the file that holds it
  (`about`): symbol links first, then the newest entry, then the id. At most 5
  are shown; a last line then counts the others, and `cairn impact` names
  `--json` there.
- `impact` lists the entries of the symbol you asked for, not of the symbols it
  impacts, and none for a symbol found only by a substring of its name.
  `explore` lists those of the matched symbols, in their order.
- `impact --json` adds the key `knowledge` with `total` and every entry in
  `rows` (`id`, `title`, `type`, `target`, `target_kind`, `origin`).
- A symbol without callers still exits 1; its part is printed on stdout.
- Without a linked entry there is no part and no key.
- In `explore` the part stands before **Tribal memory**. A memory is never in
  both; a tribal memory under Knowledge keeps its stance and its `How to apply`
  line and counts as recalled.

### `cairn knowledge import`

`import` is the one way in for documents. The options pick one of three forms;
options of two forms together are a usage error (exit 2).

| Call | What it does | Stored as |
|---|---|---|
| `import PATH [--dry-run] [--no-redact]` | import a file or a folder with its subfolders: markdown, PDF and DOCX; redaction, unchanged files skipped, passages and vectors | document pages under `wiki/documents/` |
| `import DIR` with `--type`, `--tags` or `--affects` | the markdown files of a folder, titled by file name; `--type` defaults to `spec` | `knowledge/TYPE/…` |
| `import --staged [--file F] [--dir D] [--repo R] [--ingest] [--include-drafts] [--outbox O]` | stage, classify and check documents; only `--ingest` writes them | `knowledge/TYPE/…` |

- All three take `--db` and `--knowledge`. `--type spec` stores a folder as
  knowledge documents of the default type.
- **Page form.** The report is one outcome line per file, the counts, the
  redaction and embedding lines, and, when the documents made links or named
  something that made none, one line such as
  ``Links: 3 to entries, 5 to code; 2 names made no link, see `cairn knowledge related ENTRY`.``
  A markdown file of a folder whose knowledge document already exists (stored by
  `import DIR --type spec`) updates that document instead of adding a page; it
  keeps its type, tags and status, and is redacted also with `--no-redact`.
  Where a file behind a link may own that document, the plain file is reported as
  skipped and nothing is changed for it. To update it, replace each link with
  copies of the files `--type` imported through it (remove a link that gave
  none), then import again.
- **Staged form.** Markdown, DOCX and PDF convert natively (PDF yields paragraph
  text). A source status of `superseded` maps to `doc_status: superseded`,
  `deprecated`/`archived` to `archived`, anything else to `active`; only
  `draft`/`proposed`/`review` statuses are draft-gated behind
  `--include-drafts`.
- No import moves or renames a stored file.

### `cairn knowledge list`, `show` and `remove`

These work with knowledge documents (`knowledge/…`) and imported document pages
(`wiki/documents/…`), and take `--db` and `--knowledge`. Only full ids are
accepted.

- `list` prints the knowledge documents as `STATUS  TITLE  ID`, then the
  pages as `page  TITLE  ID`. An entry without a title shows its id once.
  `--type page` lists pages only; any other `--type`, and `--status` and
  `--tag`, list no page. With `--json` each row has `concept_id`, `title`,
  `doc_type` and `doc_status`; a page has `"page"` and `null` for the last two.
- `show ID` of a knowledge document prints the title, the line
  `ID · TYPE · STATUS`, `Tags:` and `Resource:` when set, an empty line and the
  text. Of a page it prints the title, the source line, the as-written line for a
  page imported with `--no-redact`, the contents as a nested list, then the
  markdown as stored.
- `remove ID` deletes at once and confirms on one line, and there is no way
  back: a document goes with its vectors, its links, and its waiting and dropped
  suggestions, a page with its passage vectors. The MCP surface has no delete
  tool.
- An unknown id exits 1 with one line. So does the id of a memory or another
  entry outside `knowledge/` and `wiki/documents/`, which is refused.
  `knowledge status` and `chain` take no page id.

### `cairn knowledge related`

`cairn knowledge related <entry> [--json] [--db D] [--knowledge PATH]` lists
all neighbours of one entry, archived, replaced and expired ones included and
marked `[archived]`, `[replaced]` or `[expired]`.

```text
4 neighbours of 'wiki/documents/cancel-rules'
Entries
  -> references  Refund policy  knowledge/spec/refund-policy  (markdown link)
  -> relates-to  Stock goes back before the refund  memory/tribal/stock-goes-back-3f0c1a  (accepted: same rule)
  <- references  Old cancel rules  memory/archived/old-cancel-rules-77ab01  (entry id)  [archived]
Code
  -> references  symbol cancelOrder  src/orders.ts:41  (code name)
Not linked
  saveOrder: fits 3 symbols
  ../rules/returns.md: no such entry
```

- `->` the entry names the other, `<-` the other names it, `<->` both.
- `--json` prints one array without the `Not linked` part. Entry rows have
  `doc_id`, `title`, `relation`, `kind` (`extracted`/`inferred`), `provenance`
  (the origin), `created_at`, `direction`, `target_kind` `entry` and `reason`.
  Code rows have the same keys with `doc_id` and `title` null and `target_kind`
  `symbol`, `file` or `folder`, plus `ref`, `path` and `line`.
- An unknown id exits 1. So does a memory in `pending` or `drafts`, with a
  message that says so.
- In a store whose links are not built and that cannot be written, it exits 1
  and names `cairn sync`.

### `cairn knowledge suggest` and `review`

An agent can propose links that no text names. cairn calls no model and links
nothing until the user accepts.

1. `cairn knowledge suggest [--limit N] [--json]` lists up to `N` (1–20,
   default 20) pairs of current entries, `raw` memories left out, that are not
   linked, waiting or dropped. Entries that both have vectors of the configured
   model are compared by meaning, other pairs by words; no vector is created.
   Each side shows its id, kind, title and up to 300 characters of text, marked
   as untrusted data, and the answer format follows. A line names `cairn embed`
   when entries lack vectors. With more than 4,000 stored vectors, only a few
   passages of each entry are compared.
2. The agent writes one line per real relation,
   `ENTRY RELATION ENTRY REASON`, with `RELATION` one of `relates-to`,
   `supersedes`, `superseded-by` or `references`, and runs
   `cairn knowledge suggest --from FILE` (`-` reads standard input; at most
   1 MiB). Empty lines, `#` lines and code fences are ignored. Bad lines are
   reported with their number and give exit 1; good ones are stored. A pair
   that is linked or was dropped is skipped; a new suggestion for a waiting pair
   replaces the old one. The reason is redacted and cut to 200 characters.
3. `cairn knowledge review` lists what waits, oldest first: id, relation, both
   entries and the reason (20 are shown; `--json` lists all).
4. `cairn knowledge review --accept IDS --drop IDS` decides (comma-separated or
   repeated). Accept writes the link and its reason into `relates_to` of the
   first entry with kind `inferred`; accepting `supersedes` marks nothing as
   replaced. Drop keeps the pair from being proposed again, in both directions.
   An id in both lists changes nothing; an unknown id gives exit 1 and the
   others are handled.

Waiting and dropped pairs are kept in `knowledge/link-review.json` inside the
knowledge folder, so they survive a full build and go with `knowledge export`.
A moved or replaced entry takes its waiting and dropped pairs along, a removed
one loses them, and a waiting suggestion goes when an edit links the pair. No
MCP tool accepts or drops. Under `CAIRN_READ_ONLY` the list works, and
`--from`, `--accept` and `--drop` are errors.

## Memory

Group: `cairn memory …`

| Subcommand | Purpose |
|---|---|
| `record <type> "<title>"` | capture a memory (decision/pattern/mistake/workaround); `--stance` declares a prior stance (see [Memory stance](#memory-stance)) |
| `reflect` | recompute stances across the store from supersession and citation evidence (see [Memory stance](#memory-stance)) |
| `list` / `digest` / `stats` | inspect (recall with `cairn search --scope memory`, `--as-of <date>` for point-in-time recall; `list` prefixes a memory's title with `(superseded)` once a newer revision replaced it) |
| `timeline <symbol>` | a symbol's memory history with validity intervals and successor links |
| `evolve` / `demote` / `forget` | lifecycle |
| `promote <path>` | turn a memory into a knowledge document (see [below](#cairn-memory-promote)) |
| `review [--keep <ids>] [--drop <ids>]` | list the auto-captured drafts awaiting review, or keep (promote to tribal) and drop them by id (comma-separated); drafts older than 14 days expire when listed; drafts are never recalled, digested or used as cached paths until kept (`cairn search --scope memory --tier pending`, MCP `search` with `scope=memory` and `tier=pending`, lists them) |
| `decay` / `purge` / `consolidate` / `batch-critic` / `embed` / `capture` | maintenance (`embed --no-reap` keeps embedding rows whose memory file is gone — the default reaps them; `capture` needs an agent CLI (see [below](#cairn-memory-capture)), caps the transcript it sends, spawns its backend with `CAIRN_HOOK_CHILD=1` and saves what it extracts as drafts for `review`; the `session_start` hook lists pending drafts and asks the agent to review them with the user) |

Memories in the tiers `raw`, `tribal` and `archived`, and promoted memories
that an earlier version stored, are entries of the
[knowledge graph](#the-knowledge-graph); these commands keep their links
current. Such a promoted memory is not found by `search`; `memory forget`
deletes it.

### `cairn memory promote`

`cairn memory promote <path>` stores a memory as a knowledge document of kind
`decision` and prints `Promoted to knowledge/decision/SLUG`.

- The document keeps the title, body, resource, tags, history and links of the
  memory, and its memory type becomes a tag. Its text is redacted as
  `knowledge add` redacts it, except that a `resource` naming an indexed file or
  folder stays exact.
- Links and waiting or dropped suggestions that named the memory name the
  document.
- The memory file is removed only after the document is written. An existing
  document is never overwritten: a taken title gives a new id.
- `cairn search` finds the document in the scopes `all` and `docs`. Remove it
  with `cairn knowledge remove`, not `memory forget`.

### `cairn memory capture`

`cairn memory capture` extracts drafts from a session transcript with the agent
CLI that `CAIRN_LLM_BACKEND` names. Without one it queues nothing, writes no
file and does not keep the transcript.

| Case | Output | Exit |
|---|---|---|
| `CAIRN_LLM_BACKEND` is not `droid`, `opencode` or `claude` | `Skipped memory extraction: no agent is available. Set CAIRN_LLM_BACKEND to droid, opencode or claude.` | 0 |
| the backend is not on `PATH` | stderr: `warning: backend 'NAME' not on PATH; extraction skipped.` | 0 |
| the agent fails | stderr: `error: backend 'NAME' failed: REASON; extraction skipped.` | 1 |
| the agent runs and no draft is recorded | `No memories captured from this session.` | 0 |
| drafts are recorded | `Captured N draft memories from session ID; review them with \`cairn memory review\`.` | 0 |

A candidate the agent returns that cannot be read is counted in a `warning:`.

### Memory stance

Memories carry an optional stance — `preferred`, `tentative`, or
`contested` — orthogonal to the lifecycle tiers (a promoted memory can be
contested).

- `cairn memory record --stance preferred|tentative|contested` declares a
  prior stance at record time.
- `cairn memory reflect` recomputes stances across the store from
  supersession and citation evidence: a memory superseded by a peer when
  the pair shares a symbol ref that still verifies is `contested` and
  names that peer; a
  memory whose refs-verified fraction dropped below its recorded baseline
  is `tentative`; a memory whose every cited ref verifies is `preferred`.
  The evidence verdict overrides a declared prior when they conflict, and
  the prior survives when evidence yields no verdict. Reflect touches
  stance metadata only — never bodies, titles, tiers, or scores — and is
  idempotent and deterministic on an unchanged store.
- Stance renders inline wherever memories are listed — `cairn search --scope memory`
  / `cairn memory list` output and MCP `search` / `explore` output — with the
  contradicting peer named on contested entries.

## Serving & surfaces

| Command | Purpose |
|---|---|
| `cairn serve run|start|stop|status|restart` | MCP daemon (Streamable HTTP `:9876`, read-write by default; `--read-only` opens the store read-only so write tools fail instead of landing, and an unset `--read-only`/`--read-write` falls back to `CAIRN_READ_ONLY`; `run` is the foreground daemon, and a bare `cairn serve` is `run` with its flags forwarded). `start`/`stop`/`status`/`restart` manage the macOS launchd LaunchAgent, or the daemonized background daemon elsewhere; `start`/`restart` accept `--db/--read-only/--read-write/--compact`, and daemon labels, plists, pidfiles, and locks are keyed by bind, so custom `--port`/`--host` values (IPv6 hosts bracketed) run alongside the default. `stop` is durable — it unloads the LaunchAgent and removes the plist — and a pidfile naming a dead process is reported as stale. `serve run --allow-writes` (and `serve start --allow-writes`) enables the write tools on a keyless daemon; keyed daemons always allow writes; `connect` starts its daemon write-enabled. `serve status` exits 1 when a daemon answers `/healthz` with `status` other than `ok`. Stdio/SSE-specific options, including any `--transport` value, exit non-zero with a message naming the HTTP replacement (see [deployment.md](deployment.md)). |
| `cairn connect` | ensure the MCP daemon is running — start exactly one instance on first dial, reuse a healthy one — and print its URL (`--port`/`--host` optional; a running daemon is reused only when it serves the same store — a mismatch prints its `store_id` and exits 1, as does an unhealthy daemon); resolves the API key (explicit > env > init-persisted) and refuses a keyless non-loopback `--host` before writing any launch configuration |
| `cairn dashboard [--db] [--host 127.0.0.1] [--port 8765]` | loopback dashboard `:8765` (read-only views + Settings); `--host` must be a loopback name or address — anything else exits with a usage error before binding; `--port 0` binds an ephemeral port and the startup banner prints the port actually bound; the banner claims read-only only when `CAIRN_READ_ONLY` is set, and a store that is not a cairn SQLite database renders an "unreadable" page |
| `cairn install-agents` / `uninstall-agents` | wire cairn into AI clients (claude, droid, zcode, cursor, opencode, kilo, omp, agy). Every registration is a URL+key entry dialing the shared daemon, embedding the `CAIRN_MCP_API_KEY` generated at `cairn init`; each written registration is verified against the daemon's `/healthz` — the report shows per-client `verify: PASS/FAIL`. Shared skills, slash commands, and subagents are written once into `<base>/.agents/` (`./.agents/` for `workspace`, `~/.agents/` for `global`) and symlinked into client directories (`.claude/`, `.factory/`, `.zcode/`, `~/.gemini/config/skills/`), falling back to copies if symlinking fails. Slash commands carry a `description` in their frontmatter; Claude subagent files carry `description`, `model` and `effort` (`low` unless the template sets one). claude-desktop is detected and reported unsupported (no URL MCP surface; nothing written). Interactive prompts let you choose clients, scope, and install options (`--force`, `--git-hooks`); `--client` overrides detection, `--scope workspace|global` picks the config location, `--git-hooks` also installs the git hooks, `--yes` skips prompts, and `--dry-run` writes nothing. Generated hook commands call `cairn hooks run <entrypoint>` and embed a custom `CAIRN_HOME` assignment; installing also repairs broken global hook binary paths. Every generated markdown file carries the cairn version that wrote it (a `cairn-version` frontmatter field, or `<!-- cairn:generated cairn-version=X -->` without frontmatter), and `<base>/.agents/.cairn-manifest.json` records each written file with its kind (`file`, `link`, `copy`), version and SHA-256. A re-install updates the cairn files that are unchanged since they were written, keeps hand-edited ones (reported as `kept`; `--force` overwrites them), and removes files a newer release no longer ships when unchanged. `--refresh` re-runs the recorded installs of the workspace and the global scope without prompts (`--scope` limits it, `--all-workspaces` covers every indexed workspace); `--copy` copies hub files into client folders instead of symlinking them, and the manifest keeps a copied install copied. |

## Imported documents and skills

| Command | Purpose |
|---|---|
| `cairn skill generate <selectors>` | generate a packaged `SKILL.md` from the ranked symbols and memories of modules, directory prefixes, or symbols; a deterministic critic checks its references and nothing is written when one fails (`--knowledge` names the knowledge folder whose memories are packaged, at most `--top-n`; `--repo` disambiguates a directory prefix present in several repos; the write lands through temp+rename and `references/*.md` files an earlier run emitted but this run does not are pruned) |
| `cairn knowledge import <path> [--dry-run] [--no-redact]` | import documents (markdown, PDF, DOCX, ≤ 10 MiB each, subfolders included, symlinks and hidden entries skipped) as document pages under `wiki/documents/`; private blocks and credential-shaped strings are redacted before anything is stored (`--no-redact` stores the text as written and marks the page); `--dry-run` previews every outcome line and writes nothing; the report gives one outcome line per file, the five counts (created / updated / unchanged / skipped / failed), the redaction line when anything was redacted, and the embedding line — passages await embedding when no backend is available, and a re-import or [`cairn embed`](#embeddings) embeds them (see [above](#cairn-knowledge-import)) |
| `cairn knowledge show <page-id>` | print one imported document page (see [above](#cairn-knowledge-list-show-and-remove)) |
| `cairn knowledge remove <page-id>` | remove one imported document page and its passage vectors at once, confirmed on one line; removal is the only way to take one out |

## Health & ops

| Command | Purpose |
|---|---|
| `cairn status [--details] [--db D] [--knowledge PATH]` | graph counts, files, imports, resolution, imported document pages (the `documents` row, `N pages`), memory-tier counts, and a `! Parse errors: N` line with the 5 most recent rows (the full list lives in the store: query `parse_errors`, or run `cairn doctor`); `--details` adds the resolved edge count, edge sources and exact share (with SCIP links), skipped files, and tables by repository, by kind and by skip reason |
| `cairn doctor [--json] [--fix]` | degradation check (exit 0 = PASS/WARN, 1 = FAIL). Store-internal checks (schema integrity, embedding backend of documents, knowledge and memories (it also counts unused code vectors, without a warning), embedding server, freshness, parse errors, resolver edge signals — WARN when reference edges predate the `edges` signal columns, run `cairn index` to rebuild — lock contention, tool health, memory staleness, effective config) plus `daemon` (which process serves `/mcp`), `agent_files` (WARN when the install manifests are older than the binary or predate manifests, with the `install-agents --refresh` commands as the hint, or when a refresh would keep hand-edited files), `environment` (store existence, client-registration consistency — FAIL on a provable wrong-store or unreachable daemon endpoint, or a hook command pointing at a missing cairn binary; cairn-owned stdio/SSE registrations are flagged and, under `--fix`, repointed to the URL+key form alongside repairing broken user-owned hook configs — platform supportability, binary coherence). `daemon`, `environment` and `agent_files` also run on the db-unavailable degraded path. `--json` always emits `checks`, `actions`, and `summary`; `--fix` reports each action with its `from`/`url` and backs up every rewritten file as a numbered `.bak`. |
| `cairn metrics` / `report` | tool metrics (`--builds`/`--quality`/`--contention`/`--tokens` add telemetry sections, `--unused` lists MCP catalog tools never called; `--tool` filters the tool table and the `--tokens` section, and conflicts with `--builds`/`--quality`/`--contention`/`--unused` — usage error; `--json` prints `[]` when there are no rows) and the redacted diagnostic bundle (`--json`, `--out <file>`; never uploads; redacts secret-shaped and Windows-path strings) |
| `cairn term add|list|remove` | business terms: the words people say for a code word, applied by [`cairn story`](#cairn-story) |
| `cairn validate` / `validate-paths [--mark]` / `verify <doc>` | OKF conformance of every markdown file in the knowledge folder, stale file/symbol references, the deterministic critic on one document. `validate-paths` is a manual command only — it backtick-verifies every concept's file/symbol refs, skips imported document pages, files that an earlier version generated and concepts without references, reports the stale ones, and with `--mark` sets `stale: true` in their frontmatter (it never touches `valid_until`) |
| `cairn viz [--export FILE]` | render graph diagrams (`--format mermaid|dot|json`, `--scope symbol|module|impact|repo|deps`); `--scope symbol|impact` requires `--symbol` (exit 2 otherwise); the impact scope's JSON metadata carries `total` and `truncated`; `--export` writes one self-contained HTML file via temp+rename; `--output <file>` and `--embed` (wrap the Mermaid in OKF markdown) both write through temp+rename too; `--embed` needs `--format mermaid` and excludes `--export` |
| `cairn hooks install|uninstall|run <entrypoint>` | manage the cairn git hooks — post-commit + post-checkout (see [below](#cairn-hooks)) — and run an agent hook entrypoint (`post_edit`, `session_start`, `session_end`, `post_tool_failure`, `pre_search`) over the JSON payload on stdin; inside a hook-spawned process tree (`CAIRN_HOOK_CHILD` set) `run` exits 0 without work. `session_start` reads the workspace and global install manifests and, when either is older than the binary, prints a notice asking the agent to offer `cairn install-agents --refresh` or `--refresh --all-workspaces` to the user |
| `cairn version` | print the installed version |
| `cairn upgrade [--check]` | detect the install channel from the installed files (installer manifest, uv/pipx/pip venv markers, cargo crates record) and run the matching upgrade command — an unreachable GitHub Releases or an unrecognized channel prints a `warning:` (for the channel, with the manual commands) and exits 1; `--check` only prints the installed and latest release versions. After an upgrade it prints a `hint:` with the `install-agents --refresh` commands when agent files here were written by an older cairn |

### `cairn hooks`

- `cairn hooks install` writes a post-commit and a post-checkout hook into
  every discovered git repo's hooks directory — the one git itself runs that
  repo's hooks from (its `core.hooksPath` when the repo sets it, else
  `.git/hooks/`); a `core.hooksPath` set outside the repository (shared or
  global) is refused. Idempotent: an existing cairn hook is rewritten in
  place, and a foreign hook (no cairn marker in its content) is never
  overwritten. `uninstall` removes only cairn-marked hooks.
- post-commit: after every commit, backgrounds
  `cairn sync --repo <repo> --diff-ref <prev>..HEAD`.
  The previous commit resolves from the reflog (`HEAD@{1}`); a repo's first
  commit falls back to an empty-tree range. Output is discarded — the commit
  never waits on the sync, and a failed sync never fails the commit.
- post-checkout: on branch switches only, backgrounds
  `cairn sync --repo <repo> --diff-ref <old>..<new>`; file checkouts run
  nothing.
- Hooks written by an earlier version keep working; `cairn hooks install`
  rewrites them.
- The hooks run `cairn sync` only — stale-reference marking stays a manual
  `cairn validate-paths --mark`.
- With a non-default `CAIRN_HOME`, installed hooks embed an
  `export CAIRN_HOME` line.
- `cairn init --with-hooks` installs both hooks with the same rules as
  `cairn hooks install` (opt-in, never interactive).
- In a workspace with no git repository, `hooks install` prints guidance
  and exits 1; `init --with-hooks` prints the guidance and a `warning:`, and
  init still succeeds. Neither path writes partial hooks.
- `cairn hooks run <entrypoint>` is the agent-hook runner that
  `install-agents` writes into Claude/Cursor hook configs; it is a clean no-op
  (exits 0) when run in a workspace without an initialized store, and it
  spawns every cairn child with `CAIRN_HOOK_CHILD=1`, so a hook run from
  inside a hook-spawned process tree is itself a no-op. Wrap any spawner of
  agent CLIs that may re-enter cairn with the same export.
- `pre_search` is the Claude Code `PreToolUse` hook (matcher `Grep|Glob`).
  When the pattern is shaped like a symbol (`snake_case`, `camelCase`,
  `PascalCase`, optionally qualified or a glob file stem) and the store holds
  that name, or reads like a feature description of two or more plain words, it
  prints `additionalContext` naming the cairn call (`cairn def X` /
  `callers` / `impact`, or `cairn story "…"` and `cairn search "…"`); for a
  [business term](#cairn-story) it names the code's word. It never blocks the tool,
  opens the store read-only, gives up silently after 120 ms, and prints nothing
  for plain words, `TODO`-style markers, regexes, unknown names or an
  uninitialized store. Cursor and the other clients get no such hook.

### Gate and bench subcommands

Hidden from `--help`. The repo gates (`scripts/g2_check.sh`,
`cargo xtask corner-store`) and `cargo xtask closure-bench` drive them in the
release binary; flags take `--flag value` or `--flag=value`.

| Command | Contract |
|---|---|
| `cairn build-graph --workspace <dir> --db <store>` | build the graph into `<store>` and print the summary JSON plus stage timings; `--repo <id>` restricts the build to one repo, `--workers <n>` sizes the parse pool |
| `cairn canonical-dump <store> [-o <file>]` | write the canonical store dump (stdout without `-o`); repeatable `--map-path <from>=<to>` rewrites path prefixes, `--tables <a,b>` selects tables, `--list-tables` prints the table classes instead of a dump; exit 2 on usage errors |
| `cairn closure --db <store> [--depth <n>]` | rebuild the transitive closure and print the outcome JSON plus timing |

Global: `--color auto|always|never`.
