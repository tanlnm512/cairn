# Changelog

All notable changes to **cairn** (the local codebase intelligence
system) are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

> Prior to `0.4.0`, cairn was developed without a public changelog. The
> `0.4.0` entry below is the inaugural documented release; entries from future
> releases will be appended here incrementally.


## [Unreleased]

Cairn loses compass guides, generated wiki pages, the task queue, the dataflow
index, search over all workspaces, fuzzy mode, the context pack and the review
command. Imported documents, memories, workflows, confirmed flows, terms and the
code graph keep working. Commands that did nearly the same work are now one.

### Command output

- Every command that prints text uses bold headings, aligned columns and short
  status lines (`✓`, `!`, `✗`), without frames, rails or box drawing.
- **Breaking** for scripts that read text output: use `--json`, or match the new
  forms.
- Errors, warnings and hints go to stderr and start with `error:`, `warning:` or
  `hint:`. These replace `Error:`, `ERROR:`, `cairn: error:`, `Warning:`, the
  `cairn:` and `[scip]` notices of a degraded result, the `Note:` lines of
  `search` and `Stale graph:` before an answer (now `warning: stale graph:`).
  Many messages are worded shorter, and some advice that was on stdout is now on
  stderr.
- `search` prints a heading and one line per hit: the layer, the title, then
  `file:line (repo)` for code, or the id of a document, knowledge entry or memory
  without its `doc:`, `know:` or `mem:` prefix. Rank, score, `via`, symbol ids,
  excerpts and `boosted by` are no longer printed; `--json` has them.
- Piped text gets no added line breaks unless `COLUMNS` is set. `--help` is
  still wrapped at 100.
- `--json`, MCP answers, options and exit codes are unchanged by this.

### Merged commands

- **Breaking**: each old form below prints one line to stderr that names the new
  one, and exits 2. It reads no store and writes nothing.

  | Old form | New form |
  |---|---|
  | `cairn build` | `cairn index`, same options (`--repo`, `--with-closure`, `--workspace`, `--db`) |
  | `cairn build --staging` | `cairn index`, which always does it |
  | `cairn stats` | `cairn status --details` |
  | `cairn blast` | `cairn impact --diff`, same options |
  | `cairn wiki import PATH` | `cairn knowledge import PATH`, same options |
  | `cairn wiki show ID` | `cairn knowledge show ID` |
  | `cairn wiki remove ID` | `cairn knowledge remove ID` |
  | `cairn wiki`, bare or with any other word | `cairn knowledge` |
  | `cairn knowledge ingest` | `cairn knowledge import --staged`, same options |

- `cairn update` is now `cairn sync`, and takes the same options.

### Removed

- **Breaking**: the commands, options and MCP names below. A removed command or
  option prints one line to stderr that says what to use, and exits 2. A removed
  MCP tool, or a removed parameter with the value `true`, returns an error result
  with the same advice; `false` or `null` is ignored.

  | Removed | Where | What to use instead |
  |---|---|---|
  | `cairn compass` | command; with `generate`, `list`, `validate`, `gaps`, `flow-gaps` | nothing replaces it |
  | `cairn compass flow` | command | the MCP tool `generate_flow`, or `cairn knowledge workflow add` |
  | `cairn wiki generate` | command | nothing replaces it |
  | `cairn wiki status` | command | nothing replaces it |
  | `cairn wiki retry` | command | nothing replaces it |
  | `cairn wiki export` | command | nothing replaces it |
  | `cairn wiki enrich` | command | nothing replaces it |
  | `cairn task` | command; with `list`, `show`, `claim`, `complete`, `drop` | nothing replaces it |
  | `cairn dataflow` | command; with `build`, `lookup` | `cairn impact SYMBOL` or `cairn callers SYMBOL` |
  | `cairn pack` | command | `cairn search`, or the MCP tool `explore` |
  | `cairn review` | command, in every form | `cairn impact --diff --base REF`, and `cairn memory record` for what a review taught |
  | `--fuzzy` | `callers`, `callees` | nothing to pass: name matches already show when nothing precise is found |
  | `--fuzzy` | `impact`, `path` | nothing replaces it |
  | `--all-stores` | `search` | `cairn search` in each workspace |
  | `--guard` | `impact` | a qualified name, or `--strict` |
  | `--threshold` | `impact` (`search --threshold` stays) | a qualified name, or `--strict` |
  | `--polish` | `skill generate` | nothing replaces it |
  | `--tasks` | `metrics` | nothing replaces it |
  | `get_compass` | MCP tool | `explore`, or `search` with scope `docs` |
  | `fuzzy` | MCP `get_callers`, `get_callees` | nothing to pass: name matches already show when nothing precise is found |
  | `fuzzy` | MCP `impact_analysis`, `path` | nothing replaces it |
  | `all_stores` | MCP `search` | search each workspace with its own server |
  | `CAIRN_DATAFLOW_MAX_SYMBOLS` | environment variable | nothing replaces it; it is ignored without a message |

- The dashboard pages `/tasks` and `/wiki/{repo}/{page_id}`, the "Tasks" entry
  and the "Task queue" card.
- Generated wiki pages and compass guides in `search`, in the CLI, MCP and the
  dashboard. No hit has an id that starts with `wiki:`.
- The dataflow index. A new store has no `dataflow` table, an older store keeps
  its table, unread, until the next full `cairn index`, and the flags
  `dataflow_stale` and `dataflow_truncated` are no longer written.
- The Mermaid library of the dashboard, which only the generated wiki pages used.
  Mermaid code in a memory or knowledge entry shows as a code block.

### Changed

- **Breaking**: `cairn memory promote` stores the memory as a knowledge document
  of kind `decision` under `knowledge/decision/`, with its title, body, tags,
  history, links and other fields, the story and steps of a confirmed flow among
  them; the memory type becomes a tag and the memory file is gone. `search`
  finds the document in the scopes `all` and `docs`. Remove it with
  `cairn knowledge remove`, not with `cairn memory forget`.
- **Breaking**: `cairn memory capture` queues nothing. Without a usable agent
  (`CAIRN_LLM_BACKEND` set to `droid`, `opencode` or `claude`), or when the
  agent fails, it says in one line that extraction was skipped and keeps no
  transcript.
- **Breaking**: the MCP tool `generate_flow` only makes a workflow. It writes no
  compass guide, and `as_workflow=false` returns an error; use `trace_flow` to
  read the call chain. A call without `as_workflow`, which wrote only a guide
  before, now replaces an existing workflow `Flow: ENTRY`, edits by hand
  included, and the answer says so.
- `cairn context FILE` shows the knowledge linked to the file and its symbols,
  as `impact` lists it, and then a memory. It prints no compass or wiki text.
- `cairn impact` prints every result: the collision check, the warning about
  common names and the dataflow fallback are gone, and `impact --json` always
  has `impacted`.
- `cairn skill generate` writes a skill without the "Module Compass" section and
  without a polish step.
- `cairn status` has no `compass` row, and the row `wiki N articles` is now
  `documents N pages`, which counts imported documents only.
  `cairn metrics --unused` lists no removed tool.
- `cairn knowledge islands` says `not linked; see `cairn knowledge suggest`` for
  every island; `task_id` and `task_status` in its JSON are always `null`.
- `cairn validate-paths` does not check leftover files and `cairn knowledge
  remove` marks no task file. `cairn validate` still checks every markdown file.
- The dashboard page `/wiki` is now "Documents" and lists imported documents
  only.
- `/editor/file` has no `compass` key. The panel of the VS Code extension is
  named "cairn memory" and shows memories only; an older extension reads the new
  answer without an error.
- `cairn sync` takes `--file`, `--diff-ref`, `--repo`, `--knowledge` and
  `--no-decay`.
  After re-indexing it archives stale memories, renders the skills of confirmed
  flows again and updates the links of entries. With `--file` it does not
  archive or rebuild the closure.
- **Breaking**: `cairn sync` in a workspace without a repository exits 1, except
  with `--file`. An unknown `--repo` exits 1 too, in `cairn index` and `cairn sync`;
  only `cairn sync --diff-ref` takes any name in a workspace that is one
  repository, for the installed git hooks.
- `cairn index` takes `--repo` and `--with-closure`, and counts the whole store
  in its summary.
- `cairn status` also shows files, imports and resolution. `--details` adds the
  edge figures and the tables by repository, kind and skip reason.
- `cairn knowledge list` shows imported pages after the knowledge documents,
  `cairn knowledge show` prints either kind, and `cairn knowledge remove`
  removes either kind.
- `cairn knowledge import PATH` of a page prints the `Links:` line and updates
  a knowledge document that `import --type` made from the file, which
  `wiki import` did not.
- `cairn impact` without a symbol or `--diff` says which of the two to use.
- Git hooks written by this version call `cairn sync`, and the edit hook of
  agents runs `cairn sync --file`.
- `cairn metrics --builds` records an incremental run as `sync`.

### Upgrade notes

- No migration and no new index is needed. Going back to the version before still
  works on the same store and knowledge folder; a promoted memory stays a
  knowledge document. Git hooks written by this version need this version.
- **`cairn update` still works** and will be removed in a later version. It does
  what `cairn sync` does, after one line on stderr that names it.
- **Installed git hooks keep working.** `cairn hooks install` rewrites them to
  call `cairn sync`; an upgrade leaves them as they are.
- **`cairn sync` now archives stale memories**: `raw` ones after 7 days and
  `tribal` ones after 90, also when no file changed. They are archived, not
  deleted, and `--no-decay` skips it.
- **Leftover files stay.** The upgrade deletes and rewrites nothing in a
  knowledge folder. Cairn no longer reads for an answer or counts generated
  compass guides (`compass/`, except `compass/promoted-…`), generated wiki pages
  (`wiki/pages/`, `_wiki/`, `reports/architecture/`) and task files (`_tasks/`).
  `cairn validate` still checks their form, and `cairn verify ID` the file it is
  given. You may delete them by hand. Imported documents (`wiki/documents/`) and
  promoted memories are not leftovers.
- **Waiting tasks are not processed.** A waiting `doc-link` task can no longer be
  completed; `cairn knowledge suggest` lists the unlinked entries again.
- Memories promoted by an earlier version stay at their id and path and work as
  before, but `cairn context` no longer shows one whose `resource` is a folder.
  `search` does not find them.
- A superseded or expired memory stays marked so when it is promoted: `search`
  finds the document, and `impact` and `context` do not list it.
- **Refresh installed agent files.** `cairn install-agents --refresh` updates
  them to the new forms. Until then agents still read the old files. An edited
  file is kept and named.
- **Breaking**: update scripts and CI jobs that call a removed command, option or
  old form; they now exit 2. A review job can run `cairn impact --diff --base REF`.

## [0.29.0] - 2026-12-29

### Added

- **One knowledge graph.** Imported documents, knowledge documents and memories
  are the entries of one graph. An entry is linked to the entries, files,
  folders and symbols that it names: in `relates_to`, memory revisions, flow and
  workflow steps, `resource`, markdown links, entry ids, and paths and code
  names between backticks. Shared tags and affected repositories or modules make
  no link. A name that fits several targets makes none and is reported. Memories
  in `pending` or `drafts` are not in the graph until they are kept. Making and
  showing links calls no model and no server. (knowledge-graph)
- The graph updates itself after commands and MCP tools that change entries, and
  after `init`, `index`, `build`, `update`, `sync` and the refresh before a
  query. A file edited, added or deleted by hand is picked up by the next
  `index`, `build`, `update` or `sync`. (knowledge-graph)
- `cairn impact` and the MCP tools `impact_analysis` and `explore` have a part
  **Knowledge**: up to 5 current entries linked to the symbol or to its file.
  `impact --json` gets the key `knowledge`, which lists all of them. Without a
  linked entry there is no part and no key. (knowledge-graph)
- `cairn knowledge suggest` lists likely unlinked pairs of entries for an agent
  and takes its answer back with `--from`. `cairn knowledge review` lists what
  waits, and `--accept` and `--drop` decide; nothing is linked before the user
  accepts. Waiting and dropped pairs are kept in `knowledge/link-review.json`
  inside the knowledge folder. No MCP tool is added. (knowledge-graph)
- `cairn embed` creates the missing or outdated vectors of imported documents,
  knowledge and memories, and removes those of deleted files (`--no-reap` keeps
  them; so does a folder guessed from `--db` without any file of that kind). The
  new `--knowledge` option names the knowledge folder. A text that the backend
  rejects is counted as failed and does not stop the run. (split-search)

### Changed

- **Breaking**: `--mode semantic` is an error for code. With `--scope code`, and
  so with `--kind`, `--include-callers` and `--all-stores`, the CLI exits 2 and
  MCP `search` returns an error. With all layers in scope it searches documents,
  knowledge and memories, returns no code hit, also not from an accepted path,
  and adds a note that code was not searched. (split-search)
- **Breaking**: `cairn knowledge import PATH` is the one way in for documents.
  Without further options it now does what `wiki import` does: markdown, PDF and
  DOCX, redaction, unchanged files skipped, passages and vectors, pages under
  `wiki/documents/`. With `--type`, `--tags` or `--affects` it stores the
  markdown files of a folder as knowledge documents, as before. With `--staged`
  it does what `knowledge ingest` does. `wiki import` and `knowledge ingest`
  stay as aliases. Options of two of these forms together exit 2.
  (knowledge-graph)
- **Breaking**: `cairn knowledge related` takes any entry, not only a knowledge
  document. It lists entries, then symbols, files and folders, then the names
  that made no link, and marks archived, replaced and expired entries. Its
  `--json` rows change too (see Upgrade notes). (knowledge-graph)
- **Breaking**: every command uses one rule for the knowledge folder:
  `--knowledge`, then `CAIRN_KNOWLEDGE`, then the `.knowledge` beside `--db`,
  then the one of the resolved store. (knowledge-graph)
- Cairn finds code by words, and finds documents, knowledge and memories by
  words and by meaning. It creates and reads no code vectors: `index`, `build`,
  `init`, `update`, `sync`, `embed`, `search`, `explore` and `pack` use none,
  with any embedding backend. (split-search)
- A code query of several words is matched word by word against symbol names,
  qualified names, file paths and doc comments, and names are split at `_` and
  case changes: `delete article` finds `deleteArticle`. Before, the whole query
  was one phrase. With `--scope code`, a symbol whose name equals the query
  comes first. Code hits show `via keyword`, and `--threshold` has no effect on
  code. (split-search)
- `explore` and `pack` start from the same word search, so their results can
  differ from before. (split-search)
- `cairn search` contacts no embedding server with `--scope code`, and the
  default search, `explore` and `pack` contact none in a workspace without
  documents, knowledge or memories; `backend` in `search --json` is null in both
  cases. (split-search)
- `doctor`, `report`, `metrics`, the daemon's `/healthz` and the dashboard report
  embeddings for documents, knowledge and memories only. `metrics --quality`
  counts only MCP searches that used vectors, `metrics --builds` lists an
  `embed` run without a symbol count, and the dashboard drops the "Vector index"
  and "Reranker" cards and the "Embeddings" column of the projects page.
  (split-search)
- `cairn knowledge rebuild` is now a repair command. Its counts cover the whole
  graph (entries, links between entries, links to code), it lists the names that
  made no link, and it queues no task. (knowledge-graph)
- `knowledge ingest --ingest` reports `index_edges` and `index_doc_refs` for the
  whole graph, and `doc_link_tasks` is always 0. (knowledge-graph)
- Accepted links stay when a document is imported or added again or a workflow
  is synced, and a new or merged memory takes those of the memories it replaces.
  Adding a document again fails when the stored file cannot be read, instead of
  overwriting it. (knowledge-graph)
- In `explore`, a memory shown under **Knowledge** is not repeated under
  "Tribal memory". (knowledge-graph)
- The dashboard draws the new links between the knowledge documents and memories
  it shows, and the page of a knowledge document lists its related documents and
  code. (knowledge-graph)

### Fixed

- `explore` and `cairn skill` no longer send the names of code symbols to a
  configured embedding server when they look up memories by those names. Only
  the text of the query is sent; names are matched on this machine.
  (split-search)

### Removed

- **Breaking**: the `cairn embed` options `--limit`, `--no-multivector` and
  `--build-index`. They served code vectors only and now exit 2 like any unknown
  option. (split-search)
- The rerank stage, also in `local-embed` builds. Cairn downloads and loads no
  rerank model. (split-search)
- The "awaiting embed" line of `cairn sync`; `sync` and `update` embed nothing
  and contact no embedding server. (split-search)
- Links between knowledge documents that only share a tag or module (kind
  `derived`). Stored ones are never shown, and the next graph update removes
  them. (knowledge-graph)
- New `doc-link` tasks. A task that already waits can still be completed; its
  pairs then go to `cairn knowledge review` instead of into the files.
  `knowledge islands` points to `cairn knowledge suggest` instead.
  (knowledge-graph)

### Upgrade notes

- **Breaking**: in scripts, replace `--mode semantic` on code with
  `--mode hybrid` or `keyword`, and drop `--limit`, `--no-multivector` and
  `--build-index` from `cairn embed`. `cairn embed` is no longer needed for
  code. (split-search)
- **Breaking**: scripts that run `cairn knowledge import DIR` without options now
  get document pages, the report of `wiki import` and vectors from the
  configured embedding backend. Add `--type spec` for the old result. A markdown
  file whose document the old call already stored is updated there, with its id,
  type, tags and status, so no second copy appears; it is redacted also with
  `--no-redact`. This form does not follow links, and it skips a file whose
  document is uncertain because of a link. For a folder imported with another
  `--type`, keep passing that type, or a page is added beside each document. No
  stored file is moved and no id changes. (knowledge-graph)
- **Breaking**: the folder rule changes the commands that take `--db` and used
  the resolved store's folder before, such as `knowledge related`, `rebuild`,
  `embed` and `remove`, `wiki import`, `show` and `remove`, `validate-paths` and
  `verify`. If your knowledge is not beside the `--db` file, set
  `CAIRN_KNOWLEDGE`. `skill generate --knowledge` now also picks the memories it
  packages. (knowledge-graph)
- **Breaking**: with `CAIRN_DB` set and no `--db`, `skill generate` no longer
  reads the memories it packages from the `.knowledge` beside that file, but
  from the folder of the resolved store. To keep the old folder, set
  `CAIRN_KNOWLEDGE` or pass `--knowledge`. (knowledge-graph)
- **Breaking**: `knowledge related --json` stays one array and now has rows for
  code: `target_kind` is `symbol`, `file` or `folder` and `doc_id` is null.
  Scripts that expect documents only should keep the rows with `target_kind`
  `entry`. Its text output is grouped under headings. (knowledge-graph)
- **Breaking**: in `knowledge related --json`, `provenance` names where a link
  comes from: `declared` (a `relates_to` item) or `accepted` (a link you
  accepted) instead of `frontmatter:relates_to`, else `revision`, `step`,
  `resource`, `markdown link`, `entry id`, `path` or `code name`. `direction`
  can be `both`: one row instead of an `outgoing` and an `incoming` one when two
  entries link each other. A filter on the old values or on `outgoing` alone
  misses these rows. (knowledge-graph)
- No rebuild is needed for word search: it works on an existing index at once,
  and its stored code vectors are ignored. One `cairn index` drops them, frees
  the space and says so once. A full `cairn build` does the same. (split-search)
- Going back to an older Cairn after that means running its `cairn embed` again
  to get code vectors. (split-search)
- With a real embedding model such as bge-m3, a code query that describes a
  symbol in other words than the code uses can miss what it found before; this
  was not measured. (split-search)
- These settings are ignored without an error: `CAIRN_RERANK`,
  `CAIRN_RERANK_MIN_MARGIN`, the file `rerank_enabled` in the Cairn home,
  `CAIRN_FUSION`, `CAIRN_ANN_BACKEND` and `CAIRN_CHUNK_VARIANT`. (split-search)
- The `ann` check is gone from `doctor` and `doctor --json`. `report --json` no
  longer has `config.fusion` and `config.ann_backend`, and `recent_errors` lists
  no `embed_debt` events. (split-search)
- No rebuild is needed for the graph. The first `index`, `build`, `update`,
  `sync` or stored entry builds it, and so does the first `impact`, `explore`,
  `knowledge related` or `knowledge suggest` that may write to the store. This
  happens once and took under one second more in our measurement (about 460
  files and 800 entries). With `CAIRN_READ_ONLY` nothing is built: `impact` and
  `explore` answer without the Knowledge part, and `related` and `suggest` name
  `cairn sync`. (knowledge-graph)
- The counts of `knowledge rebuild` and `knowledge ingest --ingest` now include
  memories, imported documents and links made from text, so do not compare them
  with earlier ones. (knowledge-graph)
- A document search changes in two cases. Where `knowledge rebuild` had made
  `derived` links, it no longer adds documents only because they share a tag or
  module with a hit. Declared `relates_to` links between knowledge documents
  still add the linked document, and they are now stored without a `rebuild`, so
  a store where it never ran can show documents it did not show before. Links
  made from text change no search result. (knowledge-graph)
- Refresh installed agent files with `cairn install-agents --refresh`. Files
  installed earlier still suggest semantic search for code, and the refresh
  teaches agents about the Knowledge part, `suggest` and `review`, and that only
  you decide what is accepted or dropped. (split-search) (knowledge-graph)
- Going back to 0.28.0 works: the store only gets one new table, and 0.28.0 can
  open and use the store and the knowledge folder. It does not read
  `link-review.json`, and apart from `knowledge ingest` it does not keep accepted
  links when it rewrites an entry. Its `knowledge rebuild` makes shared-tag links
  again, and its full `build` drops the new table; the next graph update of the
  new version puts both right. (knowledge-graph)

### Known issues

- On Windows, `cairn index` cannot replace the index while a Cairn server has it
  open. This is older than this release. (knowledge-graph)

## [0.28.0] - 2026-12-25

### Added

- `cairn index` rebuilds the whole index step by step (census, parsing, names,
  SCIP, routes and implementations, saving) and ends with counts of routes and
  of exact, ambiguous, unresolved and inferred links. `cairn build`, `update`
  and `init` keep their options and output; `build` and `index` give the same
  graph. (ts-index-flow)
- `cairn census` previews what an index would cover: files per language,
  skipped files, tests, fixtures, generated files and SCIP state. It suggests
  excludes for generated and fixture paths, never for tests, and writes them to
  `cairn.json` only after a yes, or with `--yes`.
- NestJS routes are indexed: `@Get`, `@Post`, `@Put`, `@Patch`, `@Delete`,
  `@Options`, `@Head` and `@All` in a `@Controller` class. `cairn story` and MCP
  `trace_flow` with `story` offer them as entries, such as
  `POST /orders/bulk -> create`, and `--entry` accepts the label. One file
  gives at most its first 1,000 routes, and a path longer than 2,000 characters
  gives none. With more than 200 routes in the index, a story is compared with
  the 200 that fit best by method, path and handler name; `--entry` reaches
  every route.
- Inferred links for TypeScript and JavaScript: a call through an interface or
  abstract class is linked to every indexed implementation. `cairn callers`,
  `cairn impact` and MCP `get_callers`, `impact_analysis` and `explore` show
  them in an `Inferred` section after the precise rows; stories mark such steps
  as inferred. No precise result or count includes them. When a depth or size
  limit keeps implementations out of a story, the story says so. So does a flow
  confirmed in that state when it answers later or is rechecked, and so does
  its flow skill. An index holds at most 200,000 inferred links; the commands
  that build or sync it say on stderr when links are missing.
- `impact --json` gains an `inferred` object, and `callers --json` appends rows
  with `"resolution": "inferred"`, `target` and `reason`, only when there are
  inferred links. A script that counts callers must skip these rows. `story
  --json` marks inferred steps, exits and criteria, and gains the keys
  `inferred_helpers` and `implementations_missing` when they apply.
- An older index keeps working. If it holds TypeScript or JavaScript code that
  could have routes or inferred links, answers about that code say so once; run
  `cairn index` one time to add them. The store gains three tables,
  `type_facts`, `routes` and `inferred_links`, created by the first full build
  or `cairn index`, and an index on `imports`.

### Changed

- **`cairn build` and `cairn init` start a SCIP indexer only while
  `CAIRN_SCIP_COMMANDS` is set**, because an indexer can run code of the
  repository. Before, a known indexer such as `scip-typescript` started without
  it when `cairn.json` asked for an index that was missing or out of date;
  only `scip.commands` needed it. Existing index files are still used. Without
  the variable a missing index is skipped, and a line on stderr names the
  variable. `cairn index` follows the same rule.
- `cairn callers` and MCP `get_callers` retry with fuzzy matches only when there
  are neither precise rows nor inferred links.
- A TypeScript or JavaScript call whose receiver has a known declared type is
  resolved by that type and no longer by the method name. Calls through an
  injected class now lead to that class. Some links that were `exact` by name
  become unresolved, for example calls on library types such as `Map`, so exact
  counts can drop. Known limits are in `docs/indexing.md`.
- Saved story flows on NestJS projects may report drift, because their steps
  can change. `cairn story --recheck` lists them; run the story again with
  `--no-cache --confirm` to accept the new steps.

### Fixed

- `cairn story --recheck` goes as deep as the flow was confirmed. Before, a flow
  confirmed with another `--max-depth` than the default could be reported as
  drifted although nothing had changed. A flow confirmed by an earlier version
  has no stored depth yet: give `--max-depth` on the recheck, or confirm it again
  with `--no-cache --confirm` and that depth.
- `cairn sync` and `cairn update` give the same graph as a fresh index after an
  imported file is added, renamed or deleted, or after an `extends` or
  `implements` clause changes. A run that was stopped halfway is finished by the
  next one that covers the same repositories.
- On Windows, relative imports of TypeScript and JavaScript files are matched to
  the files they mean, as on macOS and Linux. Calls that were linked there only
  because a name is unique in the repository can now be linked by their import,
  or become ambiguous when the import fits several symbols.

### Upgrade notes

- If `cairn build` or `cairn init` should start a SCIP indexer such as
  `scip-typescript`, set `CAIRN_SCIP_COMMANDS` before you run them. Without it a
  missing index is skipped and a line on stderr names the variable; existing
  index files are still used. (ts-index-flow)
- No migration is needed: an older index keeps working, and the first full build
  or `cairn index` creates the new tables. Run `cairn index` once to add routes
  and inferred links. (ts-index-flow)
- JSON output only gains keys or marked rows. In `callers --json` the marked
  rows have `"resolution": "inferred"`; a script that counts callers must skip
  them. (ts-index-flow)
- Exact counts for TypeScript and JavaScript can drop: a call whose receiver has
  a known declared type is no longer resolved by the method name, so some links
  that were `exact` become unresolved. (ts-index-flow)

### Outside the spec flow

- chore(build): add make clean-stale to prune old build artifacts (6b5e699e)

## [0.27.1] - 2026-12-22

### Added

- `cairn term add|list|remove` records business terms: words a team uses that
  the code names differently, such as "bulletin" for `article`. Story checks,
  `explore` and `search` read a known term as its code word and print
  `Terms used`. Only code symbol lookups are translated; documents, memories,
  semantic mode and `--all-stores` use the words as typed.
- `cairn story --no-terms` checks a story without the recorded terms.
- A Grep for a known term gets a hint naming the code word, and a short query
  that matches nothing explains how to record a term once the user agrees.

## [0.27.0] - 2026-12-22

### Added

- `cairn search QUERY` ranks code, documents and memories in one list. Every
  hit names its layer and carries an id with a layer prefix (`sym:`, `doc:`,
  `wiki:`, `know:`, `mem:`). (89eb8b01)
- `cairn search --scope code|docs|memory|all` (default `all`) picks the layers
  to search. `docs` covers imported document passages, knowledge documents,
  and wiki and compass pages. (89eb8b01)
- `cairn search --mode hybrid|semantic|keyword` (default `hybrid`) picks the
  ranking: keyword (BM25 / FTS5) and vector rankings fused by reciprocal rank
  fusion, vectors only, or keyword only. A query that cannot be embedded makes
  `hybrid` answer from the keyword rankings with a note and makes `semantic`
  exit 1. (89eb8b01)
- `cairn search` options: `--all-stores`, `--include-callers` and `--kind`
  apply with `--scope code`; `--tier`, `--as-of` and `--include-superseded`
  apply with `--scope memory`. `--no-cache` searches afresh when an accepted
  path matches. (89eb8b01)
- `cairn search --limit` takes 1 to 1000 (default 20) and `--threshold` takes
  0.0 to 1.0 (default 0.3). A value outside the range exits 2. (89eb8b01)
- `cairn search`: with code in scope, matching `tribal` memories re-rank the
  code hits they reference. (89eb8b01)
- MCP `search` tool: `cairn search` with the options spelled as parameters
  (`mode`, `scope`, `all_stores`, `limit`, `threshold`, `cache`,
  `include_callers`, `kind`, `tier`, `as_of`, `include_superseded`). It
  returns the same hits, ids, order and notes. A bad value or combination
  returns an error result naming the parameter; nothing is clamped or ignored.
  (89eb8b01)
- MCP `record_memory` with `type=path` takes `tool=search` or `tool=explore`.
  (89eb8b01)
- Contributors: `cargo xtask search-bench` reports recall@10 and top-3 hit
  rate over a frozen fixture, with memory re-ranking on and off, plus the p95
  latency of a search. It exits 1 naming each failed condition. `--repo PATH`
  reports over a registered workspace's store and never gates. (89eb8b01)

### Changed

- **Breaking**: `cairn search` takes a query instead of a symbol pattern, and
  its `--refresh` and `--no-refresh` flags are gone. A symbol-name pattern
  with `*` wildcards is now
  `cairn search PATTERN --mode keyword --scope code`. (89eb8b01)
- `cairn search --all-stores` (the former `cairn federated-search`) exits 1
  with `No stores are registered.`, with `No store could be searched.`, or,
  when the workspace registry cannot be parsed, with
  `REGISTRY_PATH is not a parseable workspace registry (DETAIL)`. A store that
  cannot be searched is named in a note (the `errors` map in `--json`) and
  does not fail the search. (89eb8b01)

### Removed

- **Breaking**: `cairn semantic`, `cairn federated-search`, `cairn ask`,
  `cairn knowledge search`, `cairn wiki search` and `cairn memory search` are
  removed. Each exits 2 as an unrecognized subcommand; there is no alias. Use
  `cairn search` instead: `--mode semantic --scope code` for `semantic`,
  `--scope code --all-stores` for `federated-search`, the defaults for `ask`,
  `--scope docs` for `knowledge search` and `wiki search`, and
  `--scope memory` for `memory search`. (89eb8b01)
- **Breaking**: the MCP tools `search_symbols`, `semantic_search`,
  `federated_search`, `ask_compass`, `search_knowledge`, `wiki_search`,
  `knowledge_search` and `recall_memory` are removed (26 → 19 tools). A call
  to one returns `Unknown tool: NAME`; call `search` instead. `record_memory`
  with `type=path` no longer accepts `tool=semantic_search`. Paths recorded
  under that name keep answering matching searches. (89eb8b01)

### Upgrade notes

- Move scripts, hooks and agent prompts that call a removed CLI command or MCP
  tool to `cairn search` or the MCP `search` tool. The Removed entries above
  give each replacement. A call that passes `cairn search` a symbol pattern
  now needs `--mode keyword --scope code` and can no longer pass `--refresh`
  or `--no-refresh`. (89eb8b01)
- After `cairn upgrade`, run `cairn install-agents --refresh` (add
  `--all-workspaces` for every indexed workspace) so the installed agent
  skill, commands and agents use the new search. Files you edited are kept
  unless you pass `--force`. (89eb8b01)
- The store schema does not change, so no rebuild is needed for it. Saving a
  cached search path again replaces any legacy `semantic_search` entry. If you
  then roll back to an older version, record that one cached answer again.
  (89eb8b01)

### Known issues

- `cairn search --all-stores`: if `workspaces.json` exists but cannot be read,
  the command exits 1 with the system I/O error rather than one of its named
  messages. (89eb8b01)

## [0.26.1] - 2026-12-15

### Fixed

- Dashboard reading view: fixes a stored XSS through imported documents. A
  list item holding a link whose target contains another link no longer breaks
  out of the `href` attribute, and a code span in a list item stays code
  instead of becoming a live link. (49b6e7eb)
- Dashboard: following a link from one imported document to another keeps the
  store you selected (`?store=`). (ca5ca556)
- `--strict` (CLI and MCP) is now refused until every resolver-pinned `exact`
  edge has a `resolution_basis`. Before, an incremental `cairn update` that
  filled only some edges let it answer almost unfiltered. (ea184904)
- MCP `get_callees` no longer fails when a client passes `strict`. The tool
  does not take that option and now ignores it. (ea184904)
- Rust: a `use` inside a function body or inline module no longer binds calls
  elsewhere in the file. A module path also no longer resolves to a function
  declared inside an inline module of that file (such as `mod tests`). (ea184904)
- Rust: a crate named in a module path (`other_crate::store::open()`) resolves
  within the caller's repository first. A crate directory with the same name in
  another indexed repository no longer leaves the call unresolved or binds it
  across repositories. (ca5ca556)
- `cairn import-scip`: a reference to a symbol that several other documents
  define binds to its first definition again, which 0.26.0 left unresolved.
  rust-analyzer indexes are the exception, because they reuse one symbol for
  different items across test crates. A definition in the referencing document
  still wins. (ca5ca556)
- Contributors: `cargo xtask cli-golden` masks the cairn version, so a version
  bump no longer fails the `version` and `report` goldens. (49b6e7eb)

### Upgrade notes

- If your store was built before `resolution_basis` existed, `--strict` stays
  refused until you run a full `cairn build`. A `cairn update` alone no longer
  makes it available. (ea184904)
- If you used 0.26.0 to import a SCIP index from an indexer other than
  rust-analyzer, run `cairn import-scip` again to bind the references that
  release left unresolved. (ca5ca556)

## [0.26.0] - 2026-12-14

### Added

- cairn's wiki becomes a knowledge base for the user's own documents. `cairn wiki import PATH` brings documents into the wiki of the current workspace: every markdown, PDF and Word document under the path — subfolders included, one page per file, at most 10 MiB each — becomes a document page under `wiki/documents/` holding the whole text, a table of contents and passages split at headings, each passage embedded when an embedding backend is available and stored without vectors when none is (a later import embeds them). Private blocks and credential-shaped strings are redacted before anything is stored or embedded; `--no-redact` stores a document exactly as written and marks the page wherever it is presented; `--dry-run` previews every outcome line and writes nothing. Importing again reports each file's outcome and the five counts, updates a changed document in place, leaves an unchanged document untouched, recognises a document that has moved, embeds what was awaiting, never deletes the page of a file that has disappeared, and skips a file whose page was imported from another location. `cairn wiki show PAGE-ID` prints one page (title, source, contents, text), `cairn wiki remove PAGE-ID` deletes it with its passage vectors, and `cairn wiki status` reports document pages, passages, passages awaiting embedding and pages imported as written. (document-wiki)

- `cairn wiki search QUERY` prints passages of imported documents below the generated-page matches it has always printed, ranked by fused meaning and keyword score — `--limit` caps the passages (default 20) and `--threshold` is the similarity a passage found by meaning must reach (default 0.3). Search still answers when embeddings are missing: passages without vectors, or no embedding backend, return keyword matches with a note saying why, and a store that cannot be read is reported as document search unavailable while everything that does not need the store still answers. Two read-only MCP tools, `wiki_search` and `wiki_read`, let an agent find passages and read a page or one of its sections (cut at 16,000 characters of document text, naming where to continue); the catalog is 26 tools. The dashboard wiki catalog lists imported documents beside the generated pages, searches their passages as the user types, and serves a reading view of every document with its table of contents — a selected passage result opens at that passage, and a link to another imported document opens that page. The generated-wiki pipeline (`generate`, `retry`, `enrich`, `export`) and the knowledge commands neither list nor change a document page; a document page passes `cairn validate`, is never marked stale by `cairn validate-paths`, and counts as wiki content in `cairn status`. (document-wiki)

- `cairn callers --strict` and `cairn impact --strict` (MCP: `strict=true` on `get_callers` and `impact_analysis`) leave out edges the resolver pinned on name uniqueness alone (`resolution_basis` `same_repo` or `global`), so the answer holds only callers backed by a receiver type, the same file, an import or a SCIP index. Strict never falls back to fuzzy matches and cannot be combined with `fuzzy`; a graph built before `resolution_basis` existed is refused with a hint to run `cairn build`. The default answers are unchanged.

- Rust `use` declarations are recorded as imports, and a Rust call resolves along a module path: `open()` after `use crate::store::open`, `store::open()` after `use crate::store`, and a spelled `crate::store::open()` or `other_crate::store::open()` bind to the one free function of that name in the file that is that module. Paths through `self::` / `super::`, glob imports and re-exports stay `unresolved`. On cairn's own source this pins 1,761 more call edges (10,525 of 68,832 in total); against a rust-analyzer SCIP index 1,752 agree and none points at a different definition.

- Rust call edges resolve where the syntax pins the target, without a SCIP index: `self.method()`, `Self::f()` and `Type::f()` bind to the one member of that type, and a bare `f()` binds to the one free function `f` of the same file. Every other Rust call (a method on another value, a module path, an imported function) stays `unresolved` as before, never `ambiguous`. On cairn's own source this pins 8,739 of 68,669 call edges; against a rust-analyzer SCIP index of the same tree none of them points at a different definition outside integration-test helpers whose SCIP symbols collide. A store picks this up on its next `cairn build`.

### Changed

- `exact` edges record which resolver tier pinned them in the new `edges.resolution_basis` column (`receiver`, `same_file`, `import`, `same_repo`, `global`; added by a migration, filled for every edge by the next full `cairn build`; `cairn update` fills only the edges it re-resolves, and `--strict` is refused until the full build). `same_repo` and `global` mean the one definition of that name was picked on name uniqueness alone; `cairn report` counts them per language as `exact_name_only` and prints `N by name only` beside the exact share.

- `cairn-build` no longer depends on `cairn-query`. The embedding backends live in a new `cairn-embed` crate and the JSON rendering helpers in `cairn-util`; both engines import them, and `cairn_query::tools_search`, `cairn_query::http` and `cairn_query::json_compat` keep re-exporting the same names. `cairn_build::embeddings` reads concepts through a `ConceptSource` trait and `cairn_build::dataflow::build_dataflow_index` takes the traversal as an `ImpactSource`; the CLI supplies both.

### Fixed

- A reference no longer resolves to a symbol declared inside another file's function or method. Such a symbol has no name outside its own file, yet a unique one was bound as `exact`: a call to an external `run()` became a caller of a test's nested `run`, which put unrelated production code into that test's callers and impact. These references are now `unresolved` (or resolve to the remaining nameable definition).

- `cairn update` and repo rebuilds find the next row id with one primary-key range lookup per table instead of reading every id of six tables on each run.

- `cairn import-scip` no longer binds a reference to another file's definition when several files define the same SCIP symbol (integration-test helpers and crate roots share one symbol across test crates in a rust-analyzer index). Such a reference now resolves to the definition in its own file, or stays `unresolved` when that file has none; before, the first definition in the index won, which made production code a caller of unrelated test files. On cairn's own index 1,385 wrong `exact` edges are gone.

- `cairn install-agents --refresh` upgrades installs written before the manifest existed. Those releases stamped no ownership marker, so their files were taken for hand-edited or foreign ones: a plain refresh skipped them all, and even `--force` kept the retired `cairn-explorer.md`, `knowledge-steward.md` and `scripts/impact_guard.py`. A file now counts as cairn's and unedited when its body, without frontmatter and marker lines, matches a template body any release shipped, so a refresh replaces such files and removes retired ones; a file that matches none stays without `--force`, and a retired one stays even with it. Uninstall recognises the same files. A global Claude Code install whose `claude mcp add` reports the server already exists in the user config now counts as registered instead of failing the run. (480424f6)

- The test suites no longer leave scratch directories in the system temp directory. The `cairn-env-*`, `cairn-module-map-*`, `cairn-km-*`, `cairn-tasks-*`, `cairn-wiki-*`, `cairn-skillgen-*`, `cairn-store-schema-*`, `cairn-detect-*`, `cairn-stale-*` and `cairn-lc-*` fixtures are removed when the test ends, pass or fail; repeated `cargo test` runs had piled up thousands of them. (480424f6)

### Dependencies

- `libc 0.2` is a new runtime dependency of `cairn-cli` and, on Unix, of `cairn-daemon`: daemon pid probing and signalling go through libc instead of depending on PATH.

### Upgrade notes

- **Breaking** (shipped first in 0.25.8): the MCP tool surface is trimmed to 24 tools. Upgrading from 0.25.7 or earlier, a client that called a removed tool must call the CLI command instead — the 0.25.8 entry below names the removed tools and their replacements. The document wiki adds no upgrade step: importing is opt-in, needs no indexed code, and creates its own store on first import. (5dbc158f)

### Outside the spec flow

- The 2026-12-12 guardrail audit report is recorded in the repo, outside pull requests must carry `Signed-off-by` (DCO), the GitHub actions group is bumped, and the spec-factory write lock is git-ignored. (991072af) (b10933f6) (7f608678) (7a795775)

- Quality gates: `cargo xtask` gains a module-map registry and drift gate (the module map itself added under the architecture docs), a baseline gate for external runtime dependencies, cli-golden freezing of subcommand help output, and gates on undocumented CAIRN_* knobs and conventional commit subjects; `make gates` runs the quality ratchets and surfaces them in AGENTS.md; AGENTS.md shrinks to the commands, dropping prose that failed the ablation. (ebba0a5d) (418d96d5) (a4d558c8) (8836015c) (0325e562) (85b8fb3f) (7836c3aa)

- Agent features: routed agent instructions, versioned installs, draft memory review, story recheck and the agent-eval harness (#265); story-to-flow mapping, the path cache, Grep steering and the flow benchmark (#264). (de5cbbc3) (13b39f5e)

- **Breaking**: the oversized engine modules are split, the MCP tool surface is trimmed to 24 tools, and the platform ADR is recorded (#263). (5dbc158f)

- Supply chain: serde_json is bumped to 1.0.157 for RUSTSEC-2026-0649, -0650 and -0659, and pin-project-lite moves off the yanked 0.2.17. (f200cd46) (b3e32361)

- Windows and Linux portability: installed hook commands are recognised whatever the casing of the binary extension (`cairn.exe`), memory reference ids are separator-agnostic and legacy absolute memory refs resolve on every platform, context paths resolve with the native separator, the daemon probes and signals pids via libc without depending on PATH, the symlink copy fallback compiles on non-unix, and the musl link flags move into the root cargo config. (a2e27a02) (accee38f) (d739cfde) (c221d352) (40ff2316) (c3708be5)

- CLI and skill hardening: memory search refuses a missing store, `--db` is honoured for the ask bundle and usage errors land in metrics; uninstall safety, doctor fixes, report redaction, sync, status and metrics are hardened; unreadable embed sources are reported; three help strings and the shipped agent skill are corrected where they disagreed with the code. (b35ff3f2) (0fe6abd8) (6dcc6f2b) (2f7355db) (833ae8fb)

- Daemon and dashboard hardening: host/auth gates, IPv6 and bind lifecycle and the connection pool are hardened; a keyless daemon refuses non-loopback Host headers; every dashboard route is guarded, href segments encoded, settings validated and unreadable stores reported; `impact_analysis` honours `CAIRN_REPO_NAMESPACES` and no longer advertises a cached mode. (f0864b32) (4fd24ce4) (773e7205) (01823fe8) (552fb23d)

- Store and query hardening: transitive edges are keyed by distance with the schema version recorded, user state is carried across swaps and the WAL swap and registry are locked, ANN is filtered by embedding model with HTTP bounded and ingest hardened, graph traversals are bounded and sort deterministically, incremental reindex, embed lifecycle and drift repair are hardened, derived indexes are marked stale after a scip overlay, and the never-written `pending_sync` table is removed. (8ffd4b23) (792dbc93) (072512d4) (eede28b8) (d0171362) (f951d5d7) (bb6f87f0)

- Knowledge, tasks, blast and hooks: memory lifecycle, path validation, bundle resolution and tar export are hardened; knowledge search, YAML round-trips, islands, workflows and routing are fixed; task ids, locked critic completion and wiki queueing are hardened; blast deletion hunks, dirty-tree projection, review keying and mermaid guards are fixed; the destructive hook mark is dropped, hook recursion is guarded and agent install is hardened. (a04ebee0) (e2bdd94a) (5a6b2f7a) (3cba502b) (029975a6)

- Internal refactors: one shared HTTP URL parser and atomic file writer, flow workflows keyed by coverage with task transitions hardened, the kv line builder renamed to state its own contract, the task-result path given one owner, uncalled build, skill and dashboard helpers removed, the discarded `--stateless` flag removed, the `crate_name` smoke contract dropped, and code comments state their contract in one line. (a864aff3) (5852b702) (d572ba2d) (667ebb6c) (dcc99a40) (00db5f3d) (284221d6) (a627fd25) (a3f0cca1)

- Test suite: fixtures for git, path, swap, registry and hooks made portable to Windows and Linux with live holders, env-mutating and embedding tests serialized on shared locks and pinned to a fixed backend, the registry fixture serialized and the separator invariant asserted per twin, four unit tests made to exercise the code they change, two integration tests on the shared runner, and the doctor's embed-server mock kept serving through stray connections. (9df9f2ff) (7857d666) (979d3962) (afa9c947) (78d7c739) (72f6e607) (33f6064a) (b7ec4366) (136bdbae) (3f0937bd) (35df891e) (96e7bafe) (e730dbeb)

- Goldens: CLI and flow goldens updated in three waves, core and knowledge command contracts pinned at the CLI boundary, the golden corpus staged with its repo marker, unread store manifests and the orphan provision script deleted, attrs provenance counts corrected, and the fixture READMEs name their verifying commands. (c9584d2c) (0c66b685) (2d4bd939) (750c4c44) (7c4b7bd0) (31f814a8) (dffe0e5c) (3ff5d2a3)

- Documentation: the reference docs and the architecture pages state the CLI, daemon, dashboard, hook, missing-store, log-permission and metrics contracts as the engine implements them; the diagram pack and its rendered atlas are added and five figure labels the code contradicted are corrected; the README lists five environment knobs the engine reads; the flows backlog and coverage charts are dropped; the changelog's own tallies are fixed; the opt-in native-embed tests are documented. (ff06875e) (5b075e1f) (e294848b) (6f8a0aeb) (72695777) (2250826f) (66a03aea) (90c6816a) (a8e91244) (afba48cb) (919f88c5) (ba51d01b) (7afd0e83) (5c172671) (6a268090)

## [0.25.8] - 2026-12-10

### Added
- Versioned agent installs. Every markdown file `cairn install-agents` writes carries the cairn version (a `cairn-version` frontmatter field, or `<!-- cairn:generated cairn-version=X -->` without frontmatter), and `.agents/.cairn-manifest.json` (`~/.agents/` for the global scope) records each written file with its kind (`file`, `link` into `.agents/`, or `copy`), version and SHA-256. Re-installing updates unchanged cairn files, keeps hand-edited ones and reports them (`--force` overwrites), and removes files a release stopped shipping when unchanged, including the retired `scripts/impact_guard.py`. `cairn install-agents --refresh [--all-workspaces]` re-runs the recorded installs without prompts; `--copy` copies hub files into client folders instead of symlinking them. `cairn doctor` gains an `agent_files` check, the `session_start` hook asks the agent to offer the refresh when the installed files are older than the binary, and `cairn upgrade` prints the refresh commands.
- Claude Code `PreToolUse` hook on `Grep|Glob` (`cairn hooks run pre_search`, written by `install-agents`). When the pattern is a symbol the store holds (`snake_case`, `camelCase`, `PascalCase`, qualified, or a glob's file stem) it adds `additionalContext` naming `cairn def` / `callers` / `impact`; a feature-like phrase gets `cairn story` / `cairn ask`. It never blocks, opens the store read-only, stays silent past 120 ms, for unknown names, plain words, regexes and an uninitialized store, and honors `CAIRN_HOOK_CHILD`; other clients are untouched. Re-run `install-agents` to add it to an existing install.
- `cairn impact --include-tests`: test symbols are now hidden from the impact list by default (`Tests excluded: N`, `tests_excluded` in `--json`), and a result above 100 symbols lists 5 rows per depth instead of 20; `--json` keeps the full list.
- `cairn story` maps a user story to the flow that implements it, deterministically and offline. It ranks entry candidates (route registrations such as `router.post("/path", ...handlers)`, then functions whose names match the story, scored by idf-weighted story terms over the route, handler and traced names), traces the picked one in call-site order over precise edges, and prints numbered steps with `file:line`, collapsed helpers, the unresolved calls where the flow leaves the repo, a Mermaid diagram, and a `found` / `not_found` / `unclear` verdict with the evidence line for each acceptance criterion. `--entry` / `--entry-id` pick another candidate, `--file` or `-` read the story, `--json` prints compact JSON. The MCP `trace_flow` tool takes the same `story` argument plus `entry_id` (`entry` is no longer required), so the catalog stays at 24 tools; the agent skill routes "does the code match this story" to it. `trace_flow` nodes carry their discovery order (`seq`).
- Confirmed flows and the path cache. `cairn story --confirm` (MCP: `record_memory` with `type=flow`, the story text as `body` and an optional `entry_id`) stores the traced flow as a `path` memory in the knowledge bundle, keyed to the symbols its steps name; `record_memory` with `type=path` and `tool=explore|semantic_search` records an accepted answer (`title`: the query, `body`: the answering symbols). Before searching, `cairn story`, `trace_flow` with `story`, `explore` and `semantic_search` look for an accepted path whose stored intent matches the query (idf-weighted concept cosine of at least 0.8); when every step symbol still resolves they answer from it, labelled `Cached:` with the memory id, match, confirmations, reuses and date, and skip the ranking (a cached story answer has no candidate, helper or exit lists; criteria are judged afresh against the current source). Each hit adds a `memory_refs` row, so reuse and re-confirmation (which supersedes the earlier path and carries its counts) rank a path higher and keep it out of `cairn memory decay`. A path whose symbol was renamed, moved or removed expires through the memory validity window (`valid_until`, with `successor_symbol` when one successor is unambiguous). `--no-cache` / `cache=false` search afresh; `cairn story --knowledge` picks the bundle. The tool count stays at 24.
- Draft memory review. `cairn memory capture` (the `SessionEnd` hook) saves what it extracts as drafts in `memory/pending/`, which recall, search, the digest and the path cache skip until reviewed. The `session_start` hook lists pending drafts and asks the agent to review them with the user; `cairn memory review --keep <ids> --drop <ids>` keeps (promotes to tribal) or deletes them, and unreviewed drafts expire after 14 days. `recall_memory` with `tier=pending` lists them; the tool count stays at 24.
- Stored stories and flow skills. `cairn story --confirm` stores the story text, criterion verdicts and a fingerprint of the covered code with the flow; `cairn story --recheck [FLOW|--all]` re-runs stored stories and reports changed code, added or removed steps, lost anchors and new gaps (exit 1 on drift). Each confirmed flow renders to `.agents/skills/cairn-flow-<slug>/SKILL.md` (diagram, linked steps, business rules, story), stamped and recorded in the install manifest and linked into installed clients; `cairn build`, `cairn update` and `update --file` re-render it when its code changes, a flow that can no longer be re-derived marks its skill stale, and `cairn doctor` warns through a `flow_skills` check.
- `cargo xtask flow-bench` runs every story twice, confirming in between, and reports run-1 against run-2 tokens and median latency, cache hits, hits before any confirmation, and the cached answers' recall, precision and criteria located under `repeat`; `--compare` fails when hits drop, an early hit appears, the cached answers get worse or their tokens grow past the tolerance (latency is reported, not gated).
- `cargo xtask flow-bench` runs `cairn story` as its primary approach and reads a top-level `steps` array as the answer's steps when one is present.
- `cargo xtask flow-bench`: a story-to-flow benchmark over a small TypeScript fixture app with eight stories, their expected flows and acceptance-criterion answers, and five planted gaps (`rust/golden/bench/`). It scores step recall, precision and order, gaps detected and false alarms, and token cost against a grep baseline for every available approach; `--record` writes `rust/golden/bench/baseline.json` and `--compare` fails on regression.
- `/cairn-story <text or file>` checks a story against the code (`trace_flow` with `story`, corrections re-run, the flow recorded only after the user confirms), and a read-only `flow-analyst` agent runs that loop for Claude Code, Cursor, omp and the other hub clients. It reads through the cairn MCP tools plus Read/Grep/Glob and hands the `record_memory` call back to the main agent instead of writing.
- `cairn metrics --unused` lists the MCP catalog tools that no recorded call has used. The MCP server sends a tool-routing table in the `instructions` of its `initialize` reply; a daemon test pins that the table names only cataloged tools.
- Module map and drift gate: every engine source file is owned by exactly one of the 46 modules declared in `docs/modules/modules.json` (per-module allowed imports and owned tables, published as `docs/modules/module-map.md`), enforced by `cargo xtask module-map --check` in the quality-ratchet CI job. The gate fails on unregistered files, imports outside a module's `may_import` rules, files over 1500 production lines, undeclared table writers, import cycles and a stale map; `docs/modules/baseline.json` records the tolerated debt shrink-only (`--init` seeds it once, `--update-baseline` accepts only shrinkage). `docs/modules/index.md` explains the workflow.
- `docs/architecture-diagrams.md`: the architecture drawn at seven zoom levels (orientation, data in, data model, data out, surfaces, knowledge, operations) as Mermaid diagrams that list the files each was drawn from. Every figure is also rendered as a standalone SVG under `docs/diagrams/`; the indexing, MCP tools and deployment pages embed their figure, and `docs/diagrams/architecture.html` is the HTML edition — the text of `docs/architecture.md` followed by every figure, open from a checkout. The README shows the architecture picture and the crate figure.
- `cairn knowledge search --threshold` sets the cosine cutoff of the semantic leg; `cairn tree` and `cairn path` take `--refresh` / `--no-refresh` like the other read commands; `cairn skill generate --repo` scopes an ambiguous module prefix; `cairn serve start` and `serve restart` take `--db`, `--read-only`, `--read-write` and `--compact`, and `connect` takes `--port` and `--host` optionally; `serve status`, `connect` and the dashboard bind to any port, with daemon labels, plists, pidfiles and locks keyed by the bind.
- The agent hooks bind `SessionEnd` and `PostToolUseFailure`, and `cairn hooks run` exits without work inside a process tree a hook spawned (`CAIRN_HOOK_CHILD=1`), so an agent CLI that `cairn` launches never re-enters the hooks.
- `cairn deps --json` reports `unknown_repos`; `cairn impact` reports the substring-matched `seeds` it expanded and names the cap when it truncates; `cairn viz --scope impact --format json` reports `truncated`; `cairn federated-search --json` carries an `errors` map of the stores it could not search; `cairn doctor --json` always emits `checks`, `actions` and `summary`; `cairn report` includes `embed_debt` events.

### Changed
- The always-loaded `CLAUDE.md` / `AGENTS.md` body `cairn install-agents` writes shrinks from about 2.3k tokens to a short routing table (`explore` for code and impact questions, `trace_flow(story=...)` for stories). The skill's description now triggers on stories, requirements, ticket text, acceptance criteria, business flows and business rules; its workflow defaults to one `explore` call (before edits too) instead of a five-call chain, calls `cross_repo_deps` only when several repos are indexed, states that MCP answers skip the drift probe CLI reads run, routes PO questions to `trace_flow`, and drops the "always `cairn update` and `record_memory` after a task" step the hooks cover. The Cursor rule is a compact always-applied version. `/cairn-prep` is a single `explore`; `/cairn-refresh` regenerates the wiki and compass only with `--wiki`. Skill evals cover the one-`explore` edit routine and the story loop. On the agent-eval tasks, tool calls fall from 31 to 17 and input tokens by about a third at the same scores. `install-agents --force` now also replaces a `CLAUDE.md` / `AGENTS.md` an older cairn stamped before the manifest existed.
- Read commands no longer pay for ignored trees. The freshness probe and the gitignore loader skipped `DEFAULT_SKIP_DIRS` for source files but still walked every directory of an ignored tree such as a local `.cache/` or a `target/` for `.gitignore` files; they now prune skip dirs and directories a `.gitignore` ignores as a whole (only when no loaded spec uses `!` re-includes), and one walk serves every stored id of a repo. `cairn def` / `callers` / `impact` on this repository fall from about 13.8 s to about 0.25 s. A build still reports ignored files as skips.
- The nine oversize modules (`cmds_core`, `cmds_knowledge`, `cmds_lifecycle`, `cmds_doctor` and `agent_install` in `cairn-cli`; `graph`, `tasks`, `ingest` and `tools_km` in `cairn-query`) are split into single-behavior files under a `<name>/` directory beside a thin root that holds the `mod` declarations and `pub use` re-exports. Each file stays in its module's id in `docs/modules/modules.json`, no call site changes, and the oversize debt in `docs/modules/baseline.json` falls from 13 files to 5. The architecture, flow and module pages cite the new paths, and `docs/modules/index.md` states the layout convention.
- The slash commands `cairn install-agents` writes carry a `description` in their frontmatter, and the Claude subagent files carry an `effort` (`low` unless the template sets one). The tool descriptions in the catalog are rewritten to say when to use each tool.
- `impact_analysis`'s description in the tool catalog no longer mentions a `cached` mode; the tool has no such parameter.
- The agent skill that `cairn install-agents` writes describes the tools as they are. It told agents about a `memory purge --match` flag, `semantic_search` and `impact_analysis` parameters and a `typeHierarchy` tool that do not exist, MCP task tools that are CLI-only, an automatic supersession that needs an explicit id, a boot-time freshness catch-up the daemon never runs, and a wiki task kind that is never queued.
- `cairn build --staging`'s help text states that every full build is staged and swapped and the flag adds the before-swap hook; `cairn rationale`'s no longer claims a hotness ordering; `cairn memory record`'s says the recurrence gate captures from the second occurrence on.
- The reference docs follow the code again: the build staging story, the daemon scope and connection pooling, the `/healthz` payload, the `cairn serve` flags and the keyless write gate, the skip reasons, the CLI flag tables, the recall guidance in `AGENTS.md`, and the freshness story (a repair deferred by a busy build lock leaves a staleness banner; the engine records no row for it). The README's environment table now lists five knobs the engine reads that it did not mention.
- Code comments and docstrings state their contract in one line; the provenance from the Python port, history and rationale narrative are gone from the engine crates. No code change.
- The fixture READMEs under `rust/golden/` name the commands that verify their bytes: `cargo xtask cli-golden`, `cargo xtask parity`, `cairn canonical-dump`, and the crate-local golden tests run from the workspace root.
- The musl link flags sit in the root `.cargo/config.toml`, where the release builds read them; the nested copy under `rust/` never applied to them.
- No command creates a store it was only asked to read. `cairn def`, `callers`, `search`, `impact`, `tree`, `grep`, `semantic`, the `knowledge` and `memory` reads, `status`, `metrics`, `report`, `doctor`, `closure`, `pack`, `dataflow build`, `communities` and `import-scip` refuse a missing store instead of creating one (the graph reads with `no graph DB at … — run \`cairn build\` first`), and refuse a file that is SQLite but not a cairn store; `metrics --json` prints `[]` when there are no rows. The pre-read refresh repairs drift only for a registered workspace's store or the current workspace's home-default store, and reports a failed repair as `Stale graph: refresh failed: …` while still answering from the graph. `CAIRN_READ_ONLY` accepts `on` and `off`.
- `cairn build` with nothing to index refuses to replace a store that holds a graph, and registers the workspace only when it builds the home-default store; `cairn update --file` is a quiet no-op outside the workspace, reports `Skipped (excluded)`, and conflicts with `--diff-ref`, `--no-decay` and `--knowledge`; `cairn sync` reports the embed debt and exits 1 on errors; `--diff-ref` is validated per repository.
- The git hooks `cairn hooks install` writes run `cairn update` over the committed or checked-out range only. They look for each repository's hooks in its own `.git/hooks` or in a `core.hooksPath` the repository itself sets, and refuse one set outside it. `cairn validate-paths --mark` stays a manual command; it marks `stale: true` without touching `valid_until`, and skips tasks and memories nothing references.
- The transitive closure keeps one row per source, target and distance, so two targets that share a name each keep their own path. A migration rebuilds the table in existing stores, records the schema version in `PRAGMA user_version`, and marks the closure stale; the fast path serves a query only when the closure was built at least that deep and is fresh, and falls back to the traversal otherwise. `cairn closure` never creates a store and takes the build lock.
- SCIP occurrences that no declared symbol owns belong to the file's module symbol, and symbols of a callable kind count as `calls`; the route, `http_call` and `service_call` enrichment is gone from the build. Semantic search reads the vector index for the embedding model in use and falls back to a brute-force cosine scan when that index is empty. The dataflow and community indexes record their own staleness, and `cairn dataflow` and `cairn communities` report a stale or capped index.
- `cairn knowledge workflow sync` previews the exact step delta under `--dry-run`, rejects an ambiguous entry symbol with the definitions it found, exits 2 on a usage error and 1 when `--all` failed a workflow or could not sync any, and leaves an up-to-date bundle at exit 0; `compass flow` caps the call sequence at twenty steps and rejects an unknown `--entry-id`; `task show` prints the output spec and the owner, `task claim` without `--as` says the claim is unowned, `task complete` caps `--result-file` at 1 MiB and drops the task after four failed attempts, and `wiki search` matches every token of the query. `cairn knowledge ingest` carries `superseded`, `deprecated` and `archived` documents with their status instead of skipping them.
- `cairn uninstall --full` refuses a `CAIRN_HOME` that is a symlink, a filesystem root, the home directory or a directory holding anything but cairn data, validates an env-overridden `CAIRN_DB` or `CAIRN_KNOWLEDGE` the same way, stops the daemon on every port it manages, and exits 1 when any step fails. `cairn upgrade` exits 1 when it cannot reach the releases or the install channel is unknown. `cairn version` prints `cairn <version>`.
- A daemon is healthy only when `/healthz` answers 200 with `{"status":"ok"}` and a cairn marker; `cairn serve status` and `cairn connect` exit 1 otherwise. The daemon honours `CAIRN_READ_ONLY` and the persisted `mcp-api-key`, writes its plist and pidfile with owner-only permissions (and its log too when it daemonizes itself; under launchd, launchd creates the log), and drains on `SIGTERM` without a fixed delay; `cairn connect` reuses a running daemon only when it serves the same store. The dashboard's host check covers every route, its CSV export neutralises cells that begin with a formula character, it refuses protocol-relative links, and a store that is not SQLite renders an unreadable page instead of an empty one.
- `cairn pack` never contacts the network: it seeds lexically when the store has no embeddings, reads the closure only when it is fresh, and charges every kept item its separator so the pack stays within `--budget`.

### Fixed
- The MCP `recall_memory` tool described its `tier` filter as `decision|pattern|mistake|workaround`, which are memory types; the catalog now lists the tiers it accepts: `raw|drafts|tribal|archived`.
- The README's architecture picture showed an stdio MCP transport, 25 tools and Claude Desktop as a wired client; it shows the Streamable HTTP daemon with 24 tools, the CLI and the dashboard. The README's "How It Works" summarises the build, the runtime model and the critic-gated task queue; its "no network calls" claim holds by default (an embeddings server, when one is configured, is the outbound path); the dashboard chunks it excludes from indexing live under the `cairn-cli` crate; and the SCIP pointer links to the page that documents the overlay.
- The reference docs agree with each other and with the code where they did not. `cairn doctor` runs thirteen checks: the diagram pack said twelve and numbered its table to twelve with a "6b" row. `cairn dashboard` takes `--host` (loopback only), which the CLI reference omitted. The README's environment table and the diagram pack's now list the same thirty-one knobs, where each had knobs the other lacked (fifteen and four), and the README no longer says the doctor's `config` check prints every value — it prints thirteen. The `cairn memory` verbs are described the same way in the README, the MCP tools page and the diagram pack: `purge` was missing and `digest` was called a lifecycle verb. The README names the MCP layers as the other pages do.
- The MCP `impact_analysis` tool honours `CAIRN_REPO_NAMESPACES`, as `cairn impact` and the MCP `cross_repo_deps` tool already did; its cross-repo dependents line ignored the override.
- A keyless daemon now refuses any request whose `Host` header is not a loopback name or address on the bound port, closing the DNS-rebinding path by which a page in the browser could read a loopback daemon that has no key; keyed daemons are unchanged.
- Tests no longer depend on the machine they run on. The env-mutating tests of `cairn-store` and the embedding tests of `cairn-query` serialize on one lock each (a test that removed `HOME` could race one that read it); the memory-embed test, the daemon metrics test and the golden harnesses pin `CAIRN_EMBED_BACKEND` instead of following `~/.cairn/config.json` to an embeddings server; the `serve restart` test restores the key it sets; the dashboard banner test no longer depends on a process-wide probe cache.
- Three tests exercised their own arithmetic instead of the code: the grep column test now runs `graph_grep`, the label-padding test calls `kv`'s formatter, and the stale-marker test sets the file's mtime in-process instead of skipping itself when `touch -t` is unavailable.
- Every production read and write of a task result's path goes through `Task::result_concept_id`, in `cairn-query` and in the dashboard.
- A staged build carries the memory-validity table, the community partition, the parse errors and the other bookkeeping tables across the swap, so a full build no longer drops them; the swap checkpoints the live store first and removes the sidecars of the file it replaces. `cairn uninstall --graph-only` no longer removes whatever `CAIRN_KNOWLEDGE` points at.
- `cairn update` and `cairn sync` attempt the embed of the symbols they reindex and report the debt when the backend is unavailable; a read-path refresh records the debt without contacting the embedding server, so a read while the server is down no longer drops vectors. An embed call never runs under the read-path build lock.
- The `post_edit` hook reindexes the file it names and stays silent on success; the `validate-paths --mark` pass no longer runs from any hook and never rewrites `valid_until`. A cairn-managed hook is recognised by its generated-by line, and an uninstall leaves a user's own hook in place.
- `memory share` refuses an id outside the memory namespace, `memory forget` cannot leave it through `..`, and a promoted memory can be deleted by its promoted id. `memory list` marks a superseded memory; `memory search --limit` bounds the output; `memory capture` caps the transcript before it launches the agent CLI.
- `knowledge add` reports a replacement only when it replaces the same document, and a title that collides with another gets a hash suffix with no double dash. `knowledge export` refuses a destination that overlaps the bundle and recreates symlinks as links; the archive lands by rename. `knowledge delete` removes the index rows before the file and drops the link tasks that named the document. `knowledge islands` pairs disconnected components, so every link task it queues can be completed.
- Frontmatter round-trips multi-line strings, empty arrays, `0x`/`.inf`/`.nan` scalars and a non-default `okf_version`. The redaction that guards memories, reports and captured comments covers JSON-quoted keys, `Bearer` credentials, several credentialed URIs in one text, and leaves ordinary prose such as `To reset a password: run passwd` untouched.
- `blast` seeds a pure-deletion hunk with the symbol it deleted rather than the one above it, maps a commit range onto a dirty working tree, annotates a deleted file's dependents before the refresh, marks a name-collision row ambiguous, and never emits a Mermaid id that collides with a statement keyword. `review` keys compass and wiki lookups on the module path, and `--pre-submit` matches memories by identifier, path or backticked reference rather than by a short token.
- Task ids use the full 48 bits and are checked for collision under the bundle lock; a wiki page is promoted only with an un-fenced, non-empty `## Sources` footer; a completer that lost its claim writes nothing; a chain gets the three revise cycles the output promises; a `skill-polish` task is bound to the draft it was queued for.
- `get_callers`, `get_callees`, `impact_analysis` and `trace_flow` answer in bounded time on a wide graph and say when they truncated; a fuzzy collision is labelled ambiguous; `path` and `taint` take a budget. `semantic_search` finds a pattern with a punctuation prefix, and `federated_search` searches a store that has no embeddings even when the server is down. `explore` records bundle-relative memory paths.
- The dashboard is Host-checked on every route, `/editor/*` included; its settings save validates the ranges and the base URL before it writes, and writes `config.json` with owner-only permissions; its knowledge, wiki and task views read through the engine instead of drifted copies, and the history export and paging links keep the active filters.
- The HTTP client brackets an IPv6 host, bounds the whole exchange by a deadline, caps the response at 64 MiB and tries every resolved address. `cairn grep` numbers lines the way the indexer does, so a hit lands on the indexed line and inside the right symbol.
- `cairn doctor --fix` writes atomically with a numbered backup, records the URL it repointed from, and warns on a client config it cannot read or parse; a workspace-owned registration on another URL is a warning, not a failure. `cairn report` writes by rename and redacts JSON-quoted secrets and Windows paths.
- `cairn doctor` and `cairn connect` no longer take any 200 response for a healthy daemon, and the daemon's connection pool never parks a handle opened before a swap under the new store's identity. `cairn serve stop` leaves the plist in place when the unload fails, so the job is not orphaned, and `serve restart` keeps the key and the read-only posture of the daemon it replaces. An empty `--api-key` on a non-loopback bind is refused.
- The dashboard and `cairn memory capture` write their config and result files by rename with the owner's permissions, and the nine private rename-based writers of the CLI share one.
- A closed pipe ends the process by `SIGPIPE` instead of a panic for every command except `serve` and `dashboard`, which keep it ignored.
- `cairn semantic` exits 1 when the query embedding fails instead of reporting BM25 rows as semantic hits; `cairn ask` treats an empty answer as a negative one; `cairn context` resolves an absolute path; `cairn viz` requires `--symbol` for the scopes that need it; `--refresh` and `--no-refresh` conflict; `path --limit` and `taint --limit` reject a value below one.

### Removed
- The `cairn-explorer` and `knowledge-steward` agents, replaced by `flow-analyst`. Installing or refreshing removes the files an earlier release wrote, as long as they are unedited.
- The `pending_sync` table: the engine created, cleared and read it but never wrote a row, so the `cairn doctor` and `cairn sync` lines that reported it were always silent and the per-file staleness note on MCP results never fired. A migration drops the table from existing stores, and the shipped agent skill no longer promises that note.
- `cairn serve --stateless` and `cairn serve run --stateless`: both were accepted and discarded, and the daemon has no session-affinity switch.
- Engine surface with no caller: `ensure_fresh_force`, `is_skipped`, `path_under_skip_dir`, `maintain_dataflow_index`, `is_generic_tier_language`, the skill generator's `DEFAULT_TOP_K` and `DEFAULT_TOP_N`, the dashboard's `STORE_STATES` and `static_files`, and the `crate_name` function each crate exported together with the test that asserted it.
- The development-priority and test-coverage charts under `docs/flows/`: the coverage snapshot disagreed with the generated table on nearly every count and the backlog chart held no entries. `coverage.md` stays the live reference.
- The global `-v` / `--verbose` flag: it was accepted and never read. `federated-search --shared-embed`, `memory embed --reap` (the default reaps; `--no-reap` keeps the rows) and the `compass generate --llm` spelling (`--use-llm`) go with it.
- The route, `http_call` and `service_call` edge enrichment and its two modules: nothing read those rows. `impact_analysis`'s `include_service_edges` parameter, the dashboard's `render_markdown` and `template_source`, and the resolver and community helpers that only their own module called go with them.
- `cairn taint`, the taint source/sink registry (the `taint` tables of `cairn.json`), and the taint warnings in `explore`, `cairn blast`, `cairn review` and `cairn pack` (`taint_paths` in `blast --format json`): none of them helps map a story to its flow, and `explore` spent most of its time looking for taint paths on every call. A symbol query on this repository falls from about 1.2 s to about 0.2 s. `cairn path` and the shortest-path walk behind it stay, now in `graph/symbol_path.rs`.
- `cairn communities`, the Louvain clustering in `cairn-build`, the dashboard `/communities` page and the `# Subsystems` section of a generated compass. Existing stores lose the `communities` and `symbol_communities` tables and the `communities_stale` marker the next time a cairn command opens them (the schema migrations `communities.drop` and `agent_symbols.drop`); a full build no longer reports them as dropped indexes.
- `cairn memory share`, `cairn memory check`, the `--agent` option of `cairn memory search`, the `agent` argument of the `recall_memory` tool, and the `agent_symbols` table behind them. Single-agent recall is unchanged. `cairn dataflow` stays: the impact collision guard (`cairn impact --guard`) falls back to the dataflow index when a name collision inflates a result.
- The `knowledge_delete` and `wiki_generate` MCP tools and the `prepare_edit` parameter of `ask_compass` (26 → 24 tools). Deleting a document and queueing wiki pages are bulk or irreversible mutations, so they stay CLI-only (`cairn knowledge remove <doc_id>`, `cairn wiki generate --llm`) and the daemon's write tools are now `record_memory`, `knowledge_add`, `knowledge_status` and `generate_flow`; `prepare_edit` only appended what `file_api` already returns. The query crate's MCP-only `knowledge_delete` and `wiki_generate_text` wrappers and their goldens go with them, and the knowledge-steward and explorer agent templates no longer list `knowledge_delete`. The steward template also stops listing `memory_promote`, `memory_demote`, `memory_delete` and `memory_decay`, which are CLI-only, and tells the agent to print the `cairn memory` command for a lifecycle change instead of calling a tool.
- Unread fixture metadata: the three `manifest.json` files under `rust/golden/stores/` and `tests/fixtures/scip-indexing/provision.sh`. The attrs corpus's `provenance.json` now counts its files and bytes as committed.

## [0.25.7] - 2026-11-25

### Fixed
- A CLI lookup that finds nothing (`cairn def`, `callers`, `callees`, `search`, `impact`, `deps`, `federated-search`, `tree`, `taint`, `semantic`) and a `cairn review --gate` that blocks are recorded as `ok` in `tool_metrics`, not `error`: the command ran, and its non-zero exit status is its answer. `cairn doctor`'s `tool_health` check counted them as tool errors, so a few empty lookups made it report a failing tool on a healthy store. The exit codes are unchanged; rows written before this change stay until they leave the seven-day window.

## [0.25.6] - 2026-11-25

### Fixed
- `cairn build` names the root repository after the directory its workspace resolves to. A workspace spelled with a trailing `..` filed the graph under an empty repository id, and one that reached the repository through a symlink named it after the symlink, which `cairn sync` and the drift probe do not use.
- The embedding carry-over of a full build pairs symbols that share name, kind and line by their span, so each keeps its own vector; they all received the first one's. A shared identity that is unique on both sides still carries when the spans differ.
- The embedding carry-over writes both vector tables in one transaction. A failing statement used to leave one table carried and the other empty.
- `cairn doctor` no longer warns "no build_runs recorded" on a store whose builds ran under `CAIRN_TELEMETRY=off`. That switch writes no build runs, so the freshness check reports the last build as unknown; a store with nothing indexed is still reported as fresh.

## [0.25.5] - 2026-11-25

### Removed
- `cairn report`: the "Quality gates" section and its `quality_gates` JSON key. It counted findings in audit documents that no longer exist, and printed `unavailable` everywhere except inside the cairn checkout.
- `cargo xtask audit-status`, `cargo xtask kg-dump`, and `make audit-status`: the audit-status command fed a gate that could only report zero findings, and kg-dump had no caller. The CI quality ratchet keeps gating comment style under its existing job name.

### Fixed
- `cairn build` and `cairn update` record `build_runs` rows (`build` and `incremental`; a build row carries its file, symbol, edge and resolution counts plus stage timings). `cairn doctor`'s freshness check reads that table, so builds and hook-driven updates now count toward graph freshness.
- `cairn doctor`'s `embed_server` check sends the configured `CAIRN_EMBED_API_KEY` with its model-listing request, so a server that requires the key no longer reports "unreachable"; a rejected key is reported as such.
- `semantic_search` with an embedding-server backend sends the server's model id for the query vector instead of the row stamp, so the dense leg works again (it had been failing on every query and silently leaving keyword-only results); a failed query embedding is now reported as a "Vector scan skipped" line.
- A full build carries embeddings into the rebuilt store when two symbols in one file share name, kind and line (minified JavaScript does this): the carry-over aborted on the first such pair and left the store with no vectors. A carry-over that fits nothing now says so.
- `cairn build` run from a repository's root names that repository by its directory instead of filing the graph under an empty repository id. `cairn sync` and the CLI's drift detection look under the directory name, so they missed those rows and inserted every file a second time. Stores already filed under the empty id keep working with incremental updates, `cairn build --repo` and `cairn import-scip`, nested repositories included; the next full build re-keys them and carries their vectors across.
- `cairn embed`: the name vector of a symbol whose declaration line is longer than the base text's limit (a minified bundle, where that line is the whole file) is cut to that limit instead of being sent whole; each such batch held the embedding server for over a minute and delayed every other request. A store re-keyed by the fix above re-embeds its symbols once, because their texts now include the declaration line.
- The embedding carry-over of a full build looks symbols up per file instead of walking every symbol of the same kind for each vector; that join held the build lock for about a minute on a store of 21,000 symbols.

## [0.25.4] - 2026-11-17

### Fixed
- `cairn upgrade` cargo channel: the `cargo binstall` availability probe passed `--version` (a version-requirement flag that errors without a value), so an installed `cargo-binstall` was never detected and upgrades always fell back to a full source build; the probe now uses `-V`, and the binstall invocation passes `--no-confirm` so it cannot stall on a prompt.

## [0.25.3] - 2026-11-16

### Added
- `cairn upgrade [--check]`: detects the install channel from the installed files — the installer's `.cairn-install.json` manifest, uv/pipx/pip venv markers, or cargo's crates record — and runs the matching upgrade command; warns with manual instructions for unrecognized installs. `scripts/install.sh` now writes the manifest beside the installed binary.

## [0.25.2] - 2026-11-16

### Added
- Standalone release installer (`scripts/install.sh`) supporting `curl -LsSf https://raw.githubusercontent.com/tanlnm512/cairn/main/scripts/install.sh | sh`, `--release`, and `--version`: resolves the GitHub Release tarball for the host OS/architecture, verifies its `.sha256` checksum, and installs `cairn` into `~/.local/bin` (while keeping `--source` / direct local checkout runs on `cargo install --locked`).
- PyPI bin-wheel distribution (`cairn-intel`) via `pyproject.toml` (`[tool.maturin] bindings = "bin"`), `scripts/wheel-smoke.sh`, and `.github/workflows/release.yml` (`wheels`, `sdist`, and Trusted Publishing `publish-pypi` jobs, with version sync in `cargo xtask bump`).

## [0.25.1] - 2026-11-16

### Added
- `install-agents` writes shared skills, slash commands, and subagents once into a `.agents/` hub (`./.agents/` for workspace scope, `~/.agents/` for global) and symlinks the client directories (`.claude/`, `.factory/`, `.zcode/`, and agy's `~/.gemini/config/skills/`) into it, falling back to plain copies when symlink creation fails; uninstalling one client keeps the hub while another client still references it, and `--client all` removes it regardless. Hook commands are validated during install: a cairn hook whose binary path no longer exists reads as not-installed (so the interactive flow preselects a repair), a workspace install repairs the broken entry in the user's global hook config, and `doctor --fix` repairs broken user-owned hook configs (workspace-owned ones are only reported). `cairn hooks run <entrypoint>` now exits 0 as a clean no-op in workspaces without an initialized store instead of failing, and interactive install/uninstall flows run through a new inline terminal picker (client multi-select with per-client status, scope single-select, install-option toggles; `uninstall-agents --scope` is optional with `workspace|global|all` validation).
- Compact MCP wire mode: `cairn serve --compact` omits every tool's `outputSchema` from `tools/list` and the `structuredContent` duplicate from tool results, and `search_symbols`/`get_callers`/`get_callees` accept `compact: true` to group rows under `[repo] file_path:` headers instead of one prefixed line per row.
- Batch symbol lookups: `find_definition`, `get_callers`, `get_callees`, and `impact_analysis` accept a comma-separated `name` or a `names` array and return one labeled section per symbol (`=== <name> ===`), turning N round-trips into one call.
- `explore` output controls: `include_source: false` drops the source-span section, and `budget` (approximate tokens) clamps the source-line allowance and appends a `[token budget: ~N / B tokens]` footer.
- `ask_compass` with both a query and `file_path` now merges the two: routing results plus the file's compass/memory context appended, replacing the previous "file_path is ignored in routing mode" note.
- CLI query subcommands (`def`, `callers`, `search`, `impact`, `pack`, `ask`, ...) record a best-effort `source='cli'` row in `tool_metrics` including stdout `resp_chars` (same gates as the daemon: `CAIRN_TELEMETRY=off` and read-only stores skip writes, with `CAIRN_TELEMETRY=on` default and a `/settings` toggle on the dashboard), and bare `cairn metrics` renders estimated per-tool token usage (`--tokens`) and retrieval quality (`--quality`) alongside call latency by default. Daemon telemetry rows carry a per-client `session_id` suffix so concurrent MCP clients are distinguishable, dispatch writes `truncate_result` / `empty_result` / `semantic_backend` quality events, retention caps the table via `CAIRN_TOOL_METRICS_MAX_ROWS` (default 50000) and `CAIRN_TOOL_METRICS_MAX_AGE_SECONDS`, and the dashboard surfaces these on `/tokens` (with `source` filtering for `mcp`/`cli` across HTML and CSV/JSON exports) and `/health` (a `Retrieval quality` card summarizing `events`).

### Fixed
- MCP tool input schemas were double-nested: `properties.<arg>` carried a second `<arg>`-keyed layer (`{"kind": {"kind": {"type": ...}}}`) from the schema-builder helper, so clients validated against a malformed shape. The catalog test now asserts every property has a top-level `type` and no nested duplicate.
- Zcode MCP registrations carry `protocolVersion: "legacy"`: zcode's 2026-07-28 wire-era codec cannot send the `ping` probe its own connection pool requires, so an unpinned registration leaves cairn in a connect/probe-fail/reconnect loop. `already_installed` treats a pin mismatch as not-installed so reinstalls rewrite existing entries.
- `cairn serve run` (and bare `cairn serve`) accept `--allow-writes` again: the write-gating change taught `serve start` and the daemon lifecycle the flag but left `serve run`'s parser without it, so every `cairn connect` / `serve start --allow-writes` wrote a launchd plist whose daemon exited at arg-parse ("unexpected argument '--allow-writes'") and crash-looped under KeepAlive. The lifecycle-composed argv is now pinned by parsing it through the real CLI parser in tests.
- The MCP write gate now covers every mutating tool: `knowledge_status` and `generate_flow` slipped past the keyless-daemon refusal (a keyless daemon without `serve --allow-writes` refused `record_memory` while still executing the other two's OKF-bundle writes — status transitions and flow/workflow docs). All six write tools are refused identically, pinned by a daemon test that sweeps them on a keyless daemon.
- MCP tool-schema hygiene: `get_callers`/`get_callees` no longer advertise a nonexistent `structured` argument, `record_memory` declares its optional `stance` (`preferred|tentative|contested`) in the schema, and every tool now declares the `{"result": string}` output schema its structured content already carries. The per-result truncation cap is unit-pinned (under-cap passthrough, last-newline cut, no-newline cut).

## [0.25.0] - 2026-11-11

### Added
- Full builds carry the embeddings across the staged swap: vectors are matched by their stable identity (repo, file path, file hash, qualified name, line, model) onto the rebuilt symbols, so rebuilding an unchanged workspace no longer discards the whole embedding index and forces a full re-embed (this repo: 41,660 rows, ~2.5 min, preserved). `memory_embeddings` carries wholesale; vec0 ANN mirrors still rebuild on the next embed pass (they are rowid-bound). The D5 spike behind the identity choice is recorded in cairn memory: `(repo, path, qualified_name)` alone is not unique — 227 same-name symbol groups carry distinct bodies — but with `files.hash` and `line_start` the key matched 20,084/20,084 keys across a real rebuild.
- `cairn update` (and `update --file`) re-embed changed symbols automatically when a non-hash embed backend is configured, so edited code no longer silently drops out of semantic search; with the hash backend the dropped rows are reported as an embed debt ("N symbol(s) awaiting embed — run `cairn embed`") in the update summary, and `cairn doctor` surfaces the same debt (recorded as an `embed_debt` event so a fully dropped index stays visible).
- MCP telemetry is back: every dispatched tool call records a `tool_metrics` row (tool, session, epoch `invoked_at`, duration, ok/error status, request/response sizes, capped args summary, truncation sizes; best-effort, skipped on read-only stores) — the python-era writer was lost in the rust migration while `cairn doctor`'s tool health and the dashboard's history views kept reading the table. Wire-level contract pinned by a daemon test.
- `semantic_search`'s optional rerank stage now runs in `local-embed` feature builds: an in-process bge-reranker-v2-m3 cross-encoder (fastembed `TextRerank`, cached beside the bge-m3 model, downloaded on first use) activates under `CAIRN_RERANK=1`, the `rerank_enabled` marker, or the tool's `rerank` argument; logits are sigmoid-normalized, the ranking is reordered and the tail pruned at `best - CAIRN_RERANK_MIN_MARGIN`, and survivors carry `provenance: rerank`. Default builds keep the previous behavior (fused order, `reranker_available()` false).

### Removed
- The unwired `FileWatcherService` module and its `CAIRN_WATCH` knob (cairn-build). The watcher never had a production caller — freshness is enforced pull-style by the CLI's drift probe — and the knob's only readers were the watcher and golden-capture tooling; fixture env pins were re-frozen without it.

### Fixed
- **Security**: the dashboard rejects every request whose Host header is not loopback (DNS-rebinding reads were possible on GET routes); `/healthz` discloses the store directory only to authenticated requesters — everyone else sees the file name plus a `store_id` identity hash — and carries the serving binary's `version`, which `cairn connect` checks in a reuse handshake: a daemon running an old binary is stopped and replaced on the next connect, and a daemon serving a foreign store is refused. Write tools (`record_memory`, `knowledge_add`, `knowledge_delete`, `wiki_generate`) now require an API key or an explicit `serve --allow-writes` (keyless loopback serves reads; `cairn connect` starts its daemon write-enabled so agent setups keep working). `connect` waits up to 150s for the start lock (covering the daemon's 120s start timeout) and prints errors to stderr.
- A failed daemon start no longer leaves the macOS launchd job loaded under `KeepAlive`: the lifecycle unloads the job before reporting the failure, so a daemon that cannot serve is not respawn-looped. `cairn connect` and `cairn serve restart` now resolve the API key through the client chain (explicit > env > init-persisted) — restart previously passed no key, silently downgrading a keyed remote daemon to a refused keyless bind — and every start path refuses a keyless non-loopback host before writing the plist.
- `cairn update --file` and `cairn embed` wrote to the live store without the build lock, so a concurrent full build could swap in a new DB and silently discard their writes. `update --file` now opens the store under the lock (`swap::open_locked`) and refuses with "Cannot acquire build lock" on contention; `embed` opens a pinned store (`swap::StorePin`) and re-takes the lock per batch, so a long embedding run interleaves with builds instead of blocking them. The daemon's private store-identity copy is deduplicated onto `swap::store_id`.
- `federated_search` (MCP) now opens registered stores through the shared read-only connection helper, which registers the sqlite-vec module — on stores with embeddings the tool previously ran a degraded non-vector path and returned BM25-like results instead of semantic ones. The CLI `federated-search` deduplicates onto the same walk (`tools_federation::federated_search_data`) with byte-identical output.

### Added
- Flow reference (`docs/flows/`): stable business-flow IDs F1–F9 joining code, tests, PRs, and charts — flow map with per-flow `file:line` paths, impact×effort backlog, and a per-flow test-coverage chart. `cargo xtask flow-coverage` regenerates `docs/flows/coverage.md` from `flows.json` patterns over integration test files (`--check` gates staleness); PR descriptions name affected flows (`flows: F2, F7`) and tests may tag `// F#`.
- `cairn install-agents` client selection is an interactive picker (new `crossterm` dependency): click an item to toggle it, or use space/up/down, number keys (1-9), `a` for all, scroll wheel; enter confirms, esc aborts. Not-yet-installed clients start preselected, so plain enter matches the `--yes` default. Terminals that cannot render it (piped stdio, `TERM=dumb`, unsized ptys) fall back to the previous type-the-number prompt; the picker uses the alternate screen and restores the terminal exactly on exit.
- SCIP overlay: `external` edge resolution. Reference edges whose symbol is one of the index's `external_symbols` (library/stdlib dependencies with no workspace definition) are classified `resolution='external'` instead of `unresolved` — `cairn stats` prints the bucket and no longer misreads dependency references as parser failures. The `resolution` line's share percentages are relabeled "of resolved" (they always were shares of the resolved pool, not the edge pool).
- SCIP overlay: `scip.generated.<lang>: true` in `cairn.json` keeps the index in the cairn workspace store (`<home>/<key>/scip/<lang>.scip`) instead of the repo — for projects whose index is machine-local by nature (heavyweight JVM/Android builds, embedded tool paths). Missing generated indexes regenerate into the store; unregistered workspaces degrade with a skip row.
- SCIP overlay: `scip.commands.<lang>: [argv…]` in `cairn.json` overrides the built-in indexer registry with a project-specific generation command (`$out`/`$repo` substitute the index path and workspace root) — needed where the fixed per-language specs cannot express the build (e.g. Android: extra Gradle init scripts, variant task lists, a separate aggregate step).
- SCIP overlay: stale-index guard on the build/update path, scoped to store-generated indexes. Documents whose file mtime is newer than a `scip.generated` index keep their tree-sitter edges instead of being overwritten by edges from an older revision of the file (a stale document's current symbols stay joinable, so references into it still resolve), a store index older than the workspace's files is regenerated on the next build, and the build banner reports the stale count even when no scip edges land. Committed `scip.indexes` files are trusted — their file mtime reflects checkout order, not generation time — and explicit `cairn import-scip` stays unguarded (it is an act of user intent). The scip-java install hint notes that plain `scip-java index` is known to fail on some Android/Gradle builds.
- In-process bge-m3 embedding behind an opt-in cargo feature (spec `native-embed`): `cargo install --features local-embed` builds gain `CAIRN_EMBED_BACKEND=native` (dense 1024-dim vectors stamped `native/BAAI/bge-m3`, one stamp on the corpus and query legs) and the restored `cairn embed --download-model` pre-warm, which downloads the weights into the standard HuggingFace cache and exits. Default builds stay dependency-identical: `native` resolves as unavailable with a hint naming the `local-embed` feature, and a cold cache on feature builds falls back to the hash embedder with a hint naming the pre-warm command (`cairn doctor` and the daemon `/healthz` report the native feature, cache, and row-count state; the fallback counts as a healthz degradation). The `--download-model` flag retired in 0.24.2 is back for feature builds.
- Global `--color auto|always|never` flag controlling both cairn's own output styling and clap's help/error styling. `always`/`never` override environment detection; `auto` (the default) honors `NO_COLOR`, then `CLICOLOR_FORCE`, then `CLICOLOR=0`, then TTY detection.

### Security

- `scip.commands` entries from a repo-committed `cairn.json` run only with explicit opt-in: set `CAIRN_SCIP_COMMANDS=1` to honor them. Without the env, the entry is skipped with a log line and a `scip_commands_not_allowed` skip row (visible in `cairn skips`) and tree-sitter edges are kept — a cloned repo can no longer execute its own command line during `cairn init`/`build`/`update`. Committed `scip.indexes` files and the built-in indexer registry are unaffected.
- The embedding-server transport refuses `http://` URLs on non-loopback hosts unless `CAIRN_EMBED_ALLOW_REMOTE_HTTP=1` is set, so the API key and indexed corpus cannot silently traverse the network in cleartext; `https://` remains unsupported with an explicit error.
- `workspaces.json` registry values are validated as canonical store keys (16-char lowercase hex) before being joined into paths, closing traversal-shaped keys in federated search and generated-index writes; invalid entries are dropped, never fatal.
- A `.scip` index larger than 256 MiB is refused with a `scip_index_too_large` skip row instead of being slurped into memory.
- The daemon's `/healthz` returns the absolute store path only to loopback peers (remote callers see the file name), and its embed-backend probe is cached per process instead of running a blocking TCP connect per request.

### Fixed

- Workspace discovery: a checkout containing a git submodule (a `.git` pointer file) no longer drops the root repo from the index; a newly added repo is now detected by `cairn sync` and the query-time refresh probe instead of reporting "up to date" with its files missing; a repo-filtered rebuild re-resolves other repos' incoming edges instead of leaving them permanently `unresolved`; and a build over a workspace with zero discovered repositories fails loudly instead of silently keeping the previous store's graph.
- SCIP overlay edges (`external`/`unresolved`) are no longer rewritten by the incremental name-repair pass into phantom `exact` targets.
- The daemon's writable tools (`explore`, `recall_memory`, `record_memory`, `knowledge_delete`, `generate_flow`) refuse a storeless workspace with "run `cairn build`" instead of creating an empty store file that later crash-loops `boot_guard`.
- `impact_analysis`'s closure fast path no longer misses direct callers when the seed's name is shared by another symbol (overloads); `cairn report` counts `external` edges so its totals agree with `cairn stats`; `cairn config` parses the documented nested `scip` shape (it previously always reported none configured).
- Parsers: C++ out-of-line method/constructor definitions (`void Foo::bar() {…}`) now yield symbols and their body's call edges; JavaScript/TypeScript destructuring declarations (`const { useState } = React`, `const [x, y = z] = arr`) record the bound names instead of a phantom variable named after the right-hand side.
- `memory-extract` task completions pass the critic when conforming (the compass-section gate no longer applies to memory-kind tasks); semantic knowledge search reads back `knowledge_embeddings` (query embedding + cosine, merged lexical-first) instead of always returning empty.
- Incremental sync deletes the vec0 mirror rows of grafted-out embeddings (the ANN index no longer accumulates dead rows); a file that vanishes mid-scan becomes a skip row instead of failing the whole build; `include` patterns rescue files under skip dirs (`vendor/**` etc.) as their contract promised.
- `cairn sync` and the refresh probe open their connection under the build lock, so repairs can no longer be lost to a concurrent full-build swap.
- CLI: `cairn update --file` no longer prints a false "Reindexed" success line after a no-change warning; `cairn import-scip` labels join anomalies distinctly from disagreements; `cairn version`'s help text no longer describes the retired upgrade command; `install-agents`/`uninstall-agents` resolve the workspace through the registry like every other command.

### Changed

- `cairn embed` is honest: failed batches are really counted (and committed batches survive a failed one instead of aborting the run), rows cut by `--limit` report as their own counter instead of inflating "skipped" (which now counts only genuinely up-to-date symbols), `term_df` rebuilds only when something changed, a misspelled `CAIRN_EMBED_BACKEND` errors with the accepted names instead of silently degrading to the hash embedder, and a brute-force scan that skips dimension-mismatched vectors surfaces a model/dim-mismatch hint instead of "index is empty".
- Status output is accurate: `cairn build` prints the real per-stage timings it measured instead of synthetic "done" lines; the `--staging` help no longer implies exclusivity ("build in place under the build lock" is the default, the refuse-empty guard applies either way); `update --diff-ref` distinguishes a git launch failure from an unresolvable ref; `update --file` exits non-zero when the reindex hit errors; and change detection degrades per git leg — a repo with no commits reports the `git diff HEAD` failure as a warning while untracked files still scan (previously they were dropped silently).
- `serve run` (the foreground daemon) drains on SIGTERM as well as SIGINT, so `launchctl unload` no longer cuts off in-flight calls and bundle writes mid-flight (5s drain window after the stop signal); tool-metrics rows are written from the blocking pool instead of the async worker threads.
- Name collisions and stale stores are never resolved silently: `trace_flow` lists every same-named definition before tracing the first (an ambiguous entry banner); `federated_search` reports `schema_mismatch` per store in its states (a table-less store was a bare `error`); and query results carry a "Rebuild in progress" banner while a repo sits in `repo_build_state='building'` (previously only `cairn doctor` saw the marker). Callers/impact rows were already per-repo attributed; the WP7 ladder makes their same-name seeding explicit.
- MCP `impact_analysis` rides the precomputed transitive-closure fast path at its new default depth (3): a fresh closure (`build --with-closure`, cleared by incremental updates via a `closure_state` staleness marker) serves precise traversals directly, with the DFS as fallback — previously no MCP call could take the closure at any depth. Measured on this repo: closure build ~18s one-time, default-depth impact ≤1.25s cold and ~0ms warm.
- Memory lifecycle consistency: every memory write path (`store_memory`, `demote_memory`, `promote_memory`, `decay`, `batch_critic`) now takes the bundle lock, and a tier move rewrites `memory_refs` and `memory_embeddings` keys onto the memory's new concept id — demoted memories keep their recall history and semantic leg instead of orphaning them. Decay archives tribal memories by last-recall time (a memory still being recalled stays), and `cairn update --no-decay` skips the post-update decay pass.
- The task state machine is hardened: the claim marker is removed only after the terminal transition (a stalled completion leaves the task in-progress and reclaimable after the stale window even when the marker is gone), `task complete`/`task drop` default their identity to host:pid and enforce claim ownership (`drop` of another agent's claim needs `--force`), a lost completion race no longer spawns an orphaned revise child, `wiki enrich` queues under the bundle lock, `wiki retry` caps requeues (`MAX_QUEUE_ATTEMPTS`) and reports capped pages as staying failed, and `wiki status` reports `promoted (stale: last regeneration failed)` and `failed` (not `dropped`) for exhausted chains.
- **Breaking**: one resolver and one row path for callers/callees/def/impact. `get_callers`, `get_callees`, and `impact_analysis` (MCP and CLI) now resolve their entry symbol through `find_definition`'s ladder (exact name > qualified name > substring), so qualified names like `Foo.bar` work everywhere; the CLI's duplicated query copies in `cli_rows` are deleted — `cairn callers|callees|def|impact` render the same query-layer rows the MCP tools use (`def --json` emits the current symbols schema instead of the retired python-era columns). CLI `callers`/`callees` retry fuzzy when precise is empty and exit 0 on any hit (scripts checking the exit code for "not found" must parse output instead), print a stderr notice at the result cap, and `cairn impact` gains the MCP tool's cross-repo dependents section (`cross_repo` in `--json`) honoring `CAIRN_REPO_NAMESPACES` — which the MCP `cross_repo_deps` and deps-graph tools now honor too. The fuzzy empty-result text no longer claims "checked precise and fuzzy" when only fuzzy ran, and `pattern_to_fts` exists once (in `tools_search`) instead of three times.
- Memory trust tightened: the weighted score now counts `critic_score` (weights rebalanced to sum 1.0) and a body with no code references scores `graph_verification` 0.5 instead of 1.0 — a ref-less memory at default confidence now lands in `drafts`, not `tribal` (existing memories keep their tier; new scores apply at the next capture or critic pass). Same-title supersession is gone: replacing a memory requires the new `supersedes` concept id (`record_memory` argument), and a title match alone stores a new memory and reports `possible_duplicate`. Every task-queue result and its facts are scrubbed of secret-shaped substrings, not only `memory-*` results.
- `cairn --help` renders as categorized sections (Graph store, Query the graph, Understand & review, Knowledge & memory, System) instead of one flat 52-command list, help output is styled with the cairn theme and wraps to the terminal width (clap `wrap_help`), and `build`, `update`, `search`, `def`, `callers`, `ask`, `pack`, `review` carry `Examples:` footers. Piped/`NO_COLOR` output and every pinned command's text output are unchanged (the frozen CLI goldens replay byte-identical).
- One shared HTTP/1.1 client (request, response parsing, chunked decoding incl. chunk extensions and multi-coding transfer encodings) serves the embedding transport, the daemon's lifecycle probes, and `cairn doctor`; the embedding-parity numerics (f32 decode + cosine) are shared between doctor and the dashboard with f64 accumulation.
- Install is cargo-only: `cargo binstall --git https://github.com/tanlnm512/cairn cairn-cli` (prebuilt) or `cargo install --git …` (source), plus the release tarballs. The Homebrew tap and crates.io publish jobs are removed; the `cairn-cli` crate on crates.io is an unrelated project, so `--git` is required.

### Performance
- The read-path freshness probe is a walk, not a hash: the new-file check no longer reads and SHA-256-hashes every indexable file in every repo on each CLI read (O(workspace bytes) per command) — it walks paths and stats only, content-hashing just the stat-drifted candidates. A short fixed probe-debounce stamp (`<db>.probe`, no new env knob) lets back-to-back reads skip the walk entirely; a probe that found unrepaired drift never stamps, so the retry fires immediately. Warm `cairn callers` on this repo: ~0.87 s → ~0.005 s back-to-back, ~0.5 s per isolated read.

## [0.24.2] - 2026-10-29
### Changed
- The PyPI wheel channel is retired: `pyproject.toml`, `uv.lock`, the maturin builds, and every wheel/publish job are gone. A `v*` tag now cuts the GitHub Release (changelog notes) while `release-rust.yml` attaches the binary tarballs, updates the Homebrew tap, and publishes to crates.io; Homebrew, `cargo binstall`, and the tarballs are the install channels.
- `cairn uninstall` reports the running binary and its channel-appropriate removal command instead of driving pip/pipx/uv; `cairn report` no longer prints a `python` line.
- Local CI replication (`scripts/ci-local.sh`) runs on a debian container with only the rust toolchain and prek (the python image, uv provisioning, and the wheel-smoke/build jobs are gone).
- `cairn impact --guard [--threshold N]` replaces the skill's `scripts/impact_guard.py` helper: a cycle-carrying result above the threshold prints a name-collision warning and the dataflow-index fallback instead of the raw dump (`--json` gains a `guard` object), and the agent skill no longer ships a Python script.
- Dev tooling moved to `cargo xtask` (the parity and CLI-golden oracles, canonical-dump tools, perf harnesses, and the repo gates).
- `scripts/install.sh` builds from a checkout with `cargo install` (no Python required), `scripts/uninstall.sh` forwards to `cairn uninstall`, and the SCIP test fixture regenerates with `cargo xtask scip-fixture`.
- `cairn upgrade` queries PyPI through `curl` instead of a Python interpreter.
- Release bumps run through `cargo xtask bump` (commitizen retired): it moves the Cargo workspace version, `Cargo.lock` and `pyproject.toml` together, commits and tags; `--dry-run` drafts the changelog section.
- `wheel_smoke.sh` probes the wheel with shell tools (`unzip`/`7z`, `jq`, `od`) instead of inline Python.
- The commit gates run under prek (`prek install`) instead of pre-commit, with native yaml/toml/merge-conflict/large-file hooks.
- `cargo xtask comment-style` gates long comment and doc blocks in the Rust crates (shrink-only baseline), and `cargo xtask verify-protection` requires the Rust CI gates and fails on required checks no workflow emits.
- Rust doc comments state contracts directly: provenance pointers to the retired Python implementation (parser registry, scanner filter tiers, pragma parity, MCP tool text contracts) and to deleted Python-era scripts (`tests/fixtures/golden/regenerate.py`, `scripts/regen_scip_proto.sh`) are gone; the golden-test normalization docs describe the committed `expected.json` schema instead.

### Removed
- `CAIRN_RUST_BIN`: `CAIRN_BIN` is the single engine-binary override (daemon start, `cargo xtask kg-dump`, local CI scripts).
- The stray-daemon sweep no longer recognizes python-launched `cairn serve` processes.
- The `cairn upgrade` command (and its `--check` flag): it existed to pip/pipx/uv-upgrade the wheel installs; every remaining channel (Homebrew, cargo, tarball) upgrades through its own package manager. The `upgrade --check` cli-golden case is retired with it.
- The ci.yml wheel/sdist packaging canary and the rust-parity nightly wheel-smoke job.
- The PyPI wheel channel's packaging files (`pyproject.toml`, `uv.lock`) and `scripts/rust_migration/wheel_smoke.sh`.
- Retired stubs and upgrade shims: the `download-reranker` command; the `build --lsp`, `init --import-docs`, `init --from-legacy` and `embed --install-deps/--download-model/--adopt-server-model` flags (now unknown-argument errors); the `doctor` `agent_hooks` check and every migration of `python -m cairn.hooks.claude_hooks` hook commands; pruning of the retired `impact_guard.py` skill file; unloading the `dev.cairn.sse` LaunchAgent; the automatic `./cairn` legacy-store copy in `init`; the dashboard's one-segment `/wiki/<page>` redirect; and the rebuild of pre-`(symbol, repo)` `dataflow` tables.
- The optional `cairn-intel-ingest` PDF converter package and the `CAIRN_SIDECAR_PYTHON` override: `knowledge ingest` always converts PDFs natively (paragraph text). The repo now carries no Python code outside test corpora.
- `cairn uninstall` no longer probes a Python interpreter for source-tree build debris of the retired Python package.
- The Python-only dev gates: the pytest and pip-audit/bandit CI jobs, the ruff and debug-statements pre-commit hooks, `scripts/install-dev-hooks.sh`, and `cargo xtask verify-no-code-change`.
- Dead Python-era fixture tooling: the `tests/fixtures/__init__.py` package markers and `tests/fixtures/scip-indexing/generate_heavy.py` (unrunnable in this tree — it required the retired `src/cairn/parsers/_scip_pb2.py`). The committed parser-golden and SCIP fixtures remain; both regenerate from git history when needed.
- The `openai` value of `CAIRN_EMBED_BACKEND` and `CAIRN_EMBED_OPENAI_MODEL`: an unrecognised backend name resolves to the local hash embedder.
- The `memory_validity.backfill` `schema_meta` marker: stores no longer write it.

## [0.24.1] - 2026-10-26
### Fixed
- The maturin sdist carries the declared `LICENSE` file (PyPI rejected the 0.24.0 sdist with `License-File LICENSE does not exist`); the 0.24.0 wheels already on PyPI are complete and unaffected, so source builds (`pip install --no-binary`) work again from 0.24.1. Release-tooling fixes that surfaced during the 0.24.0 Windows leg ride along: `wheel_smoke.sh` resolves the installed engine and the venv interpreter by their real `.exe` spellings before the extensionless forms (msys `ls`/`stat` report the extensionless name as existing beside the `.exe`, which direct execution tolerates and argument passing does not).

## [0.24.0] - 2026-10-26
### Added
- Native `cairn communities` (rust-only spec, FR-001, decision D-R01): a seeded, deterministic Louvain partition computed in the engine over the structural edge kinds and weights the networkx sidecar used, writing the same `communities` and `symbol_communities` tables with the same CLI flags (`--db`, `--top-k`) and output shape; acceptance is property-based — the same seed always yields the same partition and fixture modularity is at least the networkx result within 1e-6 — pinned by owner tests and a cli_golden case.
- Windows x86_64 engine support (rust-only spec, FR-007, decision D-R09): every Unix-only call site is gated or replaced (API keys via BCryptGenRandom, platform home resolution, PATHEXT-aware executable lookup, the bundle lock on `std` file locking), the daemon lifecycle runs as a detached process with a pidfile (tasklist liveness, taskkill escalation, conservative never-kill-unverified sweeps), CI gains a windows-latest leg running clippy plus the full workspace test suite, and release publishing gains the `win_amd64` wheel leg and an `x86_64-pc-windows-msvc` tarball.
- Local CI mirroring GitHub's workflows in Apple containers (`scripts/ci-local.sh` via `make ci-local`/`ci-local-rust`/`ci-local-parity`): the python jobs plus the rust gates (fmt/clippy/workspace tests/cargo-deny) and the parity oracles (self replay, cli golden, G2 base) run in a clean Linux container with persistent caches, an isolated per-arch cargo target dir, and a derived image carrying the runner tooling; `scripts/rust_migration/win_clippy_check.sh` additionally lints the Windows cfg arms from macOS.
- Native document conversion in the engine (rust-only spec, FR-002/FR-003): `knowledge ingest --file` converts `.docx` to markdown (headings, paragraphs, emphasis, lists, tables, links) and extracts `.pdf` text with no Python present; the optional high-fidelity PDF converter moved to its own `cairn-intel-ingest` package (`pip install cairn-intel-ingest`) and is used automatically when importable, keeping the AGPL dependency (pymupdf4llm) out of the engine; the `cairn-intel[ingest]` extra is retired.

### Changed
- The daemon reuses SQLite connections across tool calls (rust-only spec, FR-008, decision D-R05): each worker parks read and primary connections and revalidates the store's identity on every checkout — `(dev, inode)` on Unix, `(len, mtime)` on Windows — reopening after a build swap instead of paying a fresh connection per call; measured small-store tool p95 improves up to 3.5x (find_definition 0.983ms -> 0.281ms on the self corpus), and `scripts/rust_migration/baseline.py --compare` gates every tool at 1.5x.
- The closure performance gate is re-ruled to absolute, insert-bound numbers (rust-only spec, FR-009, decision D-R06): the self pinned store must close in <=275ms median with <=11MiB peak WAL (3x/2x the measured 91ms/5.4MiB), executable via `scripts/rust_migration/closure_bench.py --compare` — the former >=5x-vs-Python target was unreachable because the closure is insert-bound in both engines.
- `cairn build --lsp` now exits 1 naming the pyright-pass retirement instead of silently doing nothing (rust-only spec, FR-012, decision D-R07); `--lsp=false` stays a default-equal no-op.
- The PyPI wheel is the engine binary (rust-only spec, FR-004/FR-005/FR-006): maturin builds `cairn-intel` from the cargo workspace with the native `cairn` executable as its only payload (`py3-none-<platform>`, no Python launcher or module), so `pip install`, `pipx install` and `uv tool install cairn-intel` run the engine directly; wheels ship for manylinux and musllinux x86_64/aarch64 and macOS x86_64/arm64, the sdist compiles the engine with a Rust toolchain (vendored sqlite-vec and grammar sources included), and `scripts/rust_migration/wheel_smoke.sh` probes the installed product on each native release leg.

### Fixed
- Windows portability across the engine: canonical paths are stripped of the `\\?\` verbatim prefix so bundle-root containment, the task queue and path joins behave like Python's `Path.resolve()`; a store swap moves the live file aside before renaming the staged build into place (rename-over-open is denied while a parked connection holds the store) with a copy-into-place fallback; executable lookup treats a readable plain file as a candidate (no exec bit exists) and honors PATHEXT; git hooks embed forward-slash homes under git's sh; and `.gitattributes` pins LF text plus binary pdf/docx/kg fixtures so the frozen goldens are byte-stable on every checkout.

### Removed
- The Python runtime is retired end to end (rust-only spec, FR-010/FR-011): `src/cairn/` is deleted (the networkx communities module went first — `cairn communities` is native and deterministic), the `[graph-analytics]` extra and the dev-time networkx/mypy pins are gone, and the converter package's tests moved next to it under `packaging/cairn-intel-ingest/`. CI drops the mypy leg and the bandit-over-src scan (bandit now advises over `scripts/` and `packaging/`; pip-audit still audits the dev environment and the converter package), the comment-style ratchet re-scopes to the dev-script trees, and the migration oracles lose their Python-engine recording arms (`cli_golden.py --reference`, parity's venv-`cairn` lookup) — they are replay-only. Docs swept to the binary-only install: README install/development sections, `docs/cli-reference.md`, `docs/architecture.md`, `docs/indexing.md`, `docs/release-checklist.md`, AGENTS.md's CLI fallback, CONTRIBUTING, NOTICE; `scripts/install.sh` drops the retired `--semantic` path. `cairn prs`, `bench` and `eval` stay retired — the Python engine they measured is gone and the binary carries no arm for them (decision D-R10 in `specs/rust-only/decisions.md`).

## [0.23.1] - 2026-10-25
### Added
- PyPI wheels bundle the rust engine binary (spec D-011, exec-shim binding): the daemon defaults to rust when the bundled binary is present (`CAIRN_RUST_BIN` env > bundled package path > PATH; the python fallback and `CAIRN_DAEMON_IMPL` precedence are unchanged), the release pipeline injects the per-platform binary into the wheel builds while the sdist stays binary-free, and `scripts/rust_migration/wheel_smoke.sh` proves the installed product end to end (fresh venv, C-4 machine contracts, binary discovery).
- The Python engine is removed: the PyPI console script execs the bundled Rust binary for every command (the Python CLI runs only when no binary is present), the remaining CLI surface (task/wiki/hooks, lifecycle/ops, graph analytics, knowledge/workflow/memory/compass, ask/context/review) is ported to cairn-cli, and the parity oracles are frozen at the last Python capture (the Rust goldens are the spec of record).

### Fixed
- Rust store migration rebuilds a legacy `dataflow` table to its `(symbol, repo)` key whenever its shape requires it, even when the migration marker is already recorded (repairs stores opened by 0.23.0 binaries), inside one transaction; the Rust daemon's writable tool connections apply the store pragmas (WAL, mmap, sqlite-vec).
- Config files are never overwritten when they cannot be read or backed up: rust `install-agents` aborts a client whose existing config cannot be backed up (matching python), and saving dashboard settings refuses to replace an unparseable `config.json` and keeps its non-scalar keys (rust and python).
- Rust `cairn build --staging` swaps the staged store into place under the build lock instead of leaving `<db>.tmp` behind; rebuilding into a populated store replaces it (full build) or only the named repo (`--repo`) instead of failing on id collisions; rust incremental writers and the watcher take the build lock.
- Call, contains and decorator edges are attributed to the enclosing same-named owner instead of the first same-named symbol in the file; `trace_flow` reports each node and cycle at its shortest depth and explores its subtree from there (rust and python).
- Incremental update detects files changed since the last index (not only uncommitted ones), reads git paths NUL-separated and reports git failures; incoming-edge repair keeps receiver and arity signals, spans repos, chunks large name sets, leaves LSP-upgraded edges alone and keeps closure/dataflow in sync, so incremental results match a fresh build (adds nullable `edges.ref_name`, `receiver_type`, `call_arity`); import-aware resolution no longer rewards deeper wrong-module matches (rust and python).
- Flaky `flow_golden` rust test: TempStore scratch dirs named from wall-clock nanos collided under macOS parallel test threads; now named from a process-global counter.
- `install-agents` client-schema conformance, verified against each agent's official docs: agy (Antigravity) workspace installs now write the documented `.agents/mcp_config.json` instead of ignoring workspace scope, its global path is `~/.gemini/config/` on every Unix (no XDG deviation), and its entry drops the undocumented `type` field; Cursor entries drop the `type` field (its remote schema documents `url`+`headers` only); the install probe and `cairn doctor` audit both new paths.

## [0.23.0] - 2026-10-20
### Added
- The rust migration's first full campaign (spec `specs/rust-migration/`, phases 0-3): a six-crate rust workspace under `rust/` (store, query, parse, build, daemon, cli) — an rmcp streamable-HTTP daemon serving all 26 tools golden-equal against pinned store snapshots, the rayon build path (parsers for all 15 grammars, resolver triage, streaming transitive closure, incremental graft, SCIP import via prost), the clap CLI byte-compatible on the machine contracts, the dashboard on minijinja, and a `CAIRN_DAEMON_IMPL=rust` opt-in switch (`cairn connect --impl rust`). Distribution is planned dual-channel: PyPI wheels (maturin, abi3) plus Python-free release binaries. Parity is enforced by deterministic oracles — MCP golden fixtures with frozen replay arguments, the canonical `.kg` dump/diff, `cli_golden.py`, and `g2_check.sh` (python-built and rust-built stores dump-equal).
- CI gains a rust leg (fmt, clippy `-D warnings`, workspace tests, cargo-deny, release build matrix including musl-static) alongside the python matrix.

### Removed
- The legacy `docs/` and `brainstorms/` trees, keeping the operationally referenced pages (architecture, cli-reference, deployment, review-checklist, release-checklist, mcp-tools) and the README header art.

### Fixed
- Second fix wave over the 2026-10-15 audit (the post-fix rerun's 158 findings; 152 fixed, 3 refuted with evidence, 3 deferred as design decisions). Highlights:
- **Data loss and crashes (both verified highs)**: a full build whose scan indexes nothing but skips refuses to replace a populated store (the non-staging sibling of the staging guard); worktree store seeding retargets only the main repo and drops sibling rows instead of colliding, and cleans up its partial store on failure.
- **Agent installs**: registrations derive from the daemon's actual bind; the non-object config path preserves unrelated keys; the zcode `mcpServers` pop drops only cairn-stamped entries; skill-tree removal byte-matches templates so customized files survive; git hooks resolve worktree/submodule hook directories; the workspace registry registers under a lock.
- **MCP and daemon**: `record_memory` commits the pooled connection; knowledge write tools refuse under `CAIRN_READ_ONLY`; the launchd plist carries the API key; `serve restart` keeps the daemon's own bind; `serve stop` verifies shutdown; sync runs under the build lock and auto-refresh derives its workspace from the store it serves.
- **Search and graph**: a raised dense leg degrades to the sparse/fusion rescue; an explicit rerank override forces reranking on; trace flows resolve callees by symbol id; the query family honors `CAIRN_READ_ONLY`; dataflow rows scope, dedupe, and surface analysis errors and ambiguity; grep reports real lower-bound dropped counts; Java generic constructor calls and decorated Python methods index correctly; C# enum members qualify under their enum.
- **Tasks and knowledge**: stale claims are reclaimable, claim and completion run under the bundle lock, raced drops stay dropped; LLM extract failures return immediately instead of queueing duplicates; knowledge writes take the bundle lock; wiki modules match the stats bucketing, manifests validate and save under the lock, and refine de-collides page ids.
- **Dashboard and eval**: settings saves require a loopback Host (closing the DNS-rebinding CSRF path known since the 2026-09-30 audit), dropped values are reported, unicode-digit ids degrade instead of 500; telemetry buffers drain by identity; eval validates its inputs and maps parser failures cleanly; the compass LLM write path is critic-gated with collision-safe coverage keys.

### Changed
- Full-coverage fix campaign over the 2026-10-15 logic-flow audit (364 deterministically-enumerated flows, 215 findings; every finding re-verified before fixing — refuted and by-design findings documented, not papered over). Highlights by area, all with regression tests:
- **Data loss and crashes**: `cairn build --staging` refuses to swap an empty build over the live store; `cairn config` renders a clean line for a server embed backend without `CAIRN_EMBED_BASE_URL`; knowledge imports get unique slugs for same-stem files instead of overwriting one concept; the compass router's L5 knowledge layer (and the `context`/`ask_compass` memory sections) match concepts again through a shared `relativize_id` helper; a dozen commands guard the store before opening it.
- **Graph and indexing**: the dataflow cache is keyed `(symbol, repo)` with an in-place migration, purges stale rows on rebuild, and surfaces per-symbol analysis errors; C# generic base types emit inheritance edges; plain Python imports store normalized dotted module paths; pack expansion resolves callees by symbol id; `get_callers`/`get_callees` order before LIMIT; the watcher sweeps deleted untracked files; scip join-anomaly accounting counts dropped targets.
- **MCP server and daemon**: `--host` reaches the daemon plist/exec argv; `serve status` probes the daemon's configured bind; cross-store daemon reuse is refused; `serve stop` survives launchctl failures; `generate_flow` and `recall_memory` honor `CAIRN_READ_ONLY`; structured impact bypasses the dataflow cache.
- **Memory and knowledge**: uniform write→embed→commit sequencing with embed-failure deferral across record/evolve/capture/capture-event/batch-critic; one namespace guard closes cross-namespace demote/promote/evolve; promotion decisions are recorded before the write; knowledge deletes remove embedding rows before unlinking and normalize ids under relative/symlinked `CAIRN_HOME`; supersede chains rebuild start-anchored over real edges.
- **CLI contracts**: strict-refresh and git failures map to clean errors across the query family; `cairn update` exits non-zero on reindex errors and resolves `A...B` diff ranges; three-dot staging; `--dry-run` is honored on every compass write path; wiki search scopes to wiki pages and export confines paths to the target directory; the dashboard refuses saves under `CAIRN_READ_ONLY` and exits 0 on Ctrl-C; agent reinstall rewrites stale daemon URLs and rotated bearer keys and preserves foreign servers in stray opencode configs; git hooks key ownership on the template marker instead of a "cairn" substring.
- **Benchmarks and eval**: timed suites pin `CAIRN_RERANK` and `CAIRN_MAX_RESULT_CHARS` inside try/finally; scaling comparisons read the points shape and regressions exit 2; unbaselined labels are visible; eval reports carry lexical-fallback warnings; the perf-suite rerank spy no longer pins the lazy queries proxy (which poisoned later tests in a session).

### Changed
- **Breaking**: the MCP server now speaks Streamable HTTP only — one shared loopback daemon on `127.0.0.1:9876` (read-write by default, `--read-only` opt-in). The stdio and SSE transports are removed; `cairn serve --transport <any>` exits non-zero naming the daemon URL and `cairn connect`. Agent registrations are URL + key form for the 8 supported clients (Claude Desktop reported unsupported — no remote capability); `cairn init` generates a user-only `CAIRN_MCP_API_KEY` embedded in generated configs; `cairn doctor --fix` repoints legacy stdio/SSE registrations; registration verification probes `/healthz` instead of spawning processes.
- `cairn connect` starts or reuses the single daemon (flock-guarded, stray-sweeper enforced) and prints its URL; `serve start|stop|status|restart` manage the HTTP daemon (launchd on macOS, daemonize + pidfile elsewhere), and the sweeper now recognizes interpreter-prefixed `serve` processes.
- MCP rev 2026-07-28 features (MRTR, `subscriptions/listen`, header validation) arrive via SDK bump only — no hand-rolled transport code (`mcp` pin unchanged).

## [0.22.0] - 2026-10-10
### Added
- Parser conformance matrix in `docs/indexing.md`: one row per golden-fixtured language (Rust joins as the 15th), rendered by `scripts/gen_conformance_table.py` between markers and kept fresh by a staleness test; every row is green or carries an explicit tier mark (no import/hierarchy edges).
- Pyright upgrade pass is now budgeted and on by default: `cairn build` upgrades ambiguous Python call edges when pyright is available, capped by a wall-clock budget (60 s default) and a per-build edge budget (2,000 default), both configurable via `cairn.json` (`lsp.budget_seconds`, `lsp.edge_budget`); `--lsp` forces an unbounded pass, `--no-lsp` skips. Upgrades persist, so a budget-stopped pass resumes from the remainder on the next build, and the report carries `probed`/`budget_hit` for observability.
- Comment sweep: the comment-style baseline fell from 1213 to 226 grandfathered violations (81% removed) across telemetry, memory, graph, mcp_server, cli, dashboard, parsers, knowledge, and agent_install, with 321 migration ledger rows landing 317 durable rationales in tribal memory (Why/How bodies, ledgered before deletion) and executable ASTs proven identical per area; `python -m cairn.cli.system.audit_status|comment_style` no longer emits the runpy double-import warning (deferred collector imports in `report.py`), and `scripts/regen_scip_pb2.sh` now emits the trimmed `_scip_pb2.py` header so regeneration cannot reintroduce debt.
- Quality ratchet: `make audit-status` prints remaining-vs-total audit findings by priority from `docs/audits/2026-10-02.md` plus a strict `.status.json` fix sidecar, and `make comment-style` enforces the AGENTS.md comment contract over `src/` through a machine-generated shrink-only baseline (`comment-style-shrink` re-derives it after fixes; growth fails). Both gates run as the `check-comment-lengths` pre-commit hook and the `quality-ratchet` CI job, expose `ARGS=--json`, and surface as a count-only `quality_gates` section in `cairn report`. The legacy root `architecture.html` and audit report moved to `docs/diagrams/` and `docs/audits/`.
- Rationale indexing: `cairn build` captures comments whose text begins
  `NOTE:`, `WHY:`, or `HACK:` in every language with a mapped comment node
  type and persists them in an additive `rationale` table, each record
  attributed to the innermost enclosing callable or type whose span
  contains the comment line (file-level otherwise; one record per comment
  with continuation lines folded into the text; docstrings never produce
  records, and `TODO:`/`FIXME:` markers are out of scope). The new
  `cairn rationale` command (`--symbol`/`--file` targets, `--db`, `--json`)
  prints records ordered by line with kind tags (`note`/`why`/`hack`); MCP
  `explore` output adds a gated `Rationale` section when any matched symbol
  has records and omits it otherwise, with the MCP tool count unchanged;
  incremental reindex and `cairn update` delete and re-derive each affected
  file's rationale rows together with its symbols, so removed markers never
  linger.
- Freshness hooks: `cairn update --diff-ref A..B` scopes changed-file
  detection to a git ref range (range diff only — the untracked pass and
  stat fallback are skipped, and both endpoints are pre-validated so a bad
  ref is a clean error); `cairn hooks install/uninstall` manage a
  post-commit hook (backgrounds a ranged update after every commit — the
  previous commit resolves from the reflog, with an empty-tree range
  fallback on a repo's first commit — plus `cairn validate-paths --mark`,
  output discarded so the commit never waits) and a post-checkout hook
  (branch switches only; file checkouts no-op); `cairn init --with-hooks`
  installs both hooks opt-in and non-interactively. Hooks are never
  overwritten when foreign and removed only when cairn-marked; in a
  non-git workspace `hooks install` prints guidance and exits 1 while
  `init --with-hooks` warns and init still succeeds — no partial hooks
  either way.
- `cairn communities` command: deterministic Louvain community detection over
  structural edges, persisted to the `communities`/`symbol_communities`
  derived tables with global and per-community hub symbols (`--top-k`,
  default 10); a store with no structural edges reports "no communities
  found". Requires the new `[graph-analytics]` extra (`pip install
  'cairn[graph-analytics]'`) — without it the command exits with the install
  hint and leaves the store untouched.
- Dashboard `/communities` view: renders the partition with community sizes,
  hub symbols, and member drill-down (nav under Explore, after Graph).
- HTTP serving: `cairn serve --transport http` exposes the full MCP tool
  registry over Streamable HTTP with bearer-key auth (`CAIRN_MCP_API_KEY`
  env or `--api-key`, flag wins), loopback-default binding with keyless
  operation restricted to loopback binds (a non-loopback bind without a key
  refuses to start), Host-header transport security per bind class, an
  unauthenticated `/healthz` probe, an optional `--stateless` mode for
  load-balanced deployments, and a read-only default; ships with a slim
  non-root Dockerfile (`CAIRN_HOME=/data` volume, HTTP entrypoint) and
  deployment docs. Local stdio and SSE transports are unchanged.
- Memory stance overlay: memories carry an optional stance (`preferred` /
  `tentative` / `contested`, orthogonal to the lifecycle tiers);
  `cairn memory record --stance preferred|tentative|contested` declares a
  prior at record time, and the new `cairn memory reflect` recomputes
  stances across the store from supersession and citation-verification
  evidence — a memory superseded by a peer when the pair shares a symbol
  ref that still verifies is contested and names that peer, a memory whose
  refs-verified fraction dropped below its recorded baseline downgrades to
  tentative, a memory whose every cited ref verifies is preferred, and the
  evidence verdict overrides a declared prior on conflict while the prior
  survives when evidence yields no verdict. Reflect touches stance
  metadata only — never bodies, titles, tiers, or scores — and is
  idempotent and deterministic on an unchanged store; stance renders
  inline in `cairn memory search` / `list` output and MCP
  `recall_memory` / `explore` output.
- `cairn prs`: one read-only PR-triage command fusing GitHub state with the
  local graph — a six-column open-PR list (number, title, branch, author,
  CI state conservatively classified pass/fail/pending/none from
  `statusCheckRollup`, review decision) sourced from the `gh` CLI over the
  workspace's remote; `--impact PR|branch` resolves the PR's diff (fetched
  via `gh pr diff`, never local git) against its base ref to changed
  symbols with dependents (depth + resolution), listing unindexed and
  deleted changed files explicitly and stating the local index's build age
  (`Store: local index (built <age>|never)`) so impact against a stale
  store is visible; `--conflicts` ranks open-PR pairs by shared-community
  overlap of their touched symbols (largest overlap first, PR-number
  tie-break), consuming the `communities`/`symbol_communities` tables
  (never building them) and printing a `run cairn communities` hint
  instead of failing when the tables are absent or empty; `--json` emits
  the full report payload (`store`/`prs`/`impact`/`conflicts`) for agents.
  Strictly read-only on both sides: the store opens read-only with no
  freshness refresh, and gh runs only as a subprocess with pinned
  list/view/diff argv (30 s timeout, no tokens read, logged, or passed) —
  gh missing, unauthenticated, timing out, or erroring surfaces as one
  actionable error with no partial table.

### Fixed
- A4 retro of the post-audit admin-merged PRs: `cairn build --repo` no longer
  crashes with an IntegrityError on files containing `NOTE:`/`WHY:`/`HACK:`
  comments and no longer strands a permanent `building` marker (the repo-scoped
  rebuild now clears rationale rows before their foreign-key parents); the
  dashboard Communities page renders an empty panel on stores created before
  community indexing instead of erroring.
- Full-codebase audit wave (2026-10-02): 141 findings and 3 systemic clusters
  triaged; every P0, P1, and P3 finding is now closed (59 fixed, including 2
  added by the A4 retro; the remaining 87 P2 polish findings are tracked in
  the audit sidecar) across the graph, parsers, memory/LLM, MCP server,
  dashboard, wiki, knowledge, CLI, install/uninstall and scripts surfaces.
- Hooks no longer silently no-op in source checkouts: `python -m cairn.cli.main`
  runs the CLI (missing `__main__` guard), the hook fallback sites work, and the
  impact guard tolerates empty tool output.
- Graph reads converge when a parser wheel is missing: unavailable-language
  files are skipped by the drift and build scans (recorded as parser-unavailable
  skips), dropped on reindex even when never indexed, and counted so strict
  refresh settles instead of raising on every read.
- Incremental updates no longer drop cross-repo imports edges; delete-only
  diffs contribute blast-radius seeds; git octal escapes and quoted renames
  resolve to real paths; `trace_flow` visits each id once on diamond graphs;
  taint finds source→sink paths through the entry symbol.
- Memory lifecycle on the declared Python 3.10 floor: Z-suffixed timestamps
  parse (purge actually purges), aware/naive timestamp mixes degrade instead of
  crashing decay and batch-critic, memory_refs delete the id form writers
  persist, task complete/drop races are locked with the claimer enforced, and
  refusals no longer report as drops.
- Parsers: Swift properties and initializers emit symbols (goldens
  regenerated), Kotlin primary-constructor default call edges and TypeScript
  generic `implements` edges are restored, decorators land on their own
  declaration, and external SCIP indexers run inside the target repo.
- Dashboard: chains span no longer errors on NULL timestamps, each skipped
  table shows its own reason, the `dropped` task filter works, template and
  knowledge-graph JS duplication collapsed onto shared helpers.
- Wiki queue: manifest write failures surface to the CLI, `--dry-run` is
  honored in the `--llm` branch, enrich tasks carry the diagrams flag, and
  slug-collision page ids dedupe.
- Destructive/privacy scope: `uninstall --graph-only -y` resolves the
  workspace store before deleting and never widens to all of `~/.cairn`;
  config backups are no longer clobbered; hook payloads are redacted before
  truncation; non-object stdin JSON cannot crash hooks.
- Scripts and verifiers: the SCIP protobuf regen self-copy fixed,
  install-hooks.sh delegates to `cairn hooks install`, benchmark suites restore
  environment variables, SWE-bench rows are validated before destructive use,
  and the datasource/ground-truth verifiers exit via their documented
  contracts.
- Embeddings/rerank: malformed vectors skip instead of raising, the
  no-exist cache sentinel no longer counts as cached, OpenAI responses are
  envelope-validated without silent truncation, and the reranker model cache is
  locked.
- Comment and doc hygiene: decision-log prose, incident stories, task/spec
  IDs and stale docstrings stripped or corrected across the codebase; the
  flagged duplication consolidated into shared helpers.

## [0.21.2] - 2026-09-29
### Added
- Dashboard Memory detail pages: `/memory/{tier}/{slug}` renders a memory's
  body, identity, promotion history, signals and supersedes/superseded-by
  links, and the Memory list's titles link them.
- Dashboard knowledge graph covers the whole knowledge layer: memory items
  join the docs as nodes (diamonds, tier as family) and their frontmatter
  supersede pairs draw as directed edges; the node-click inspect panel
  resolves memory ids and links the memory detail pages.

### Changed
- Test-suite audit: ~200 tests removed or trimmed under the "one owner test
  per contract / no implementation mirrors" policy — source-text mirror tests
  (CSS/JS greps, import allowlists, DRY lints), near-duplicates of owner
  tests, private-constant pins, and trivially-true smoke asserts. Distinct
  edge coverage was folded into the owning tests; test-only seams
  (`MemoryStore`/`OKFMemoryStore`/`InMemoryMemoryStore`, `try_generate_index`,
  `reset_probe_cache`, `reset_tokenizer_mode`) moved into the test suite or
  were deleted.
- Documentation audit refresh: current CLI/MCP surfaces, 15-language parser
  set, optional extras, architecture diagrams, and benchmark methodology now
  match the code; the historical roadmap proposal is labeled as a snapshot.
- Configuration docs cover `CAIRN_NO_REFRESH` and `CAIRN_LLM_BACKEND`.
- Benchmark docs carry the current reference-local perf and 1,000-file
  scaling measurements.

### Fixed
- Generated Claude/Cursor hook commands shell-quote the interpreter path
  (pipx's `Application Support` location no longer exits 127), and
  reinstalling agent hooks replaces stale Cairn commands instead of treating
  any matching entrypoint as current.
- Dashboard `/health` no longer returns 500 when the embed backend is a
  server family with no resolvable `CAIRN_EMBED_BASE_URL`: the failing probe
  degrades to `None` and the page renders it as unknown.
- Dashboard history pagination no longer loops on the same page when the
  oldest row of an all-time page has a NULL `invoked_at` (legacy-shape
  `tool_metrics` tables): the `next` cursor is omitted instead of being
  unparseable.
- `cairn doctor` markup-escapes the dynamic freshness hint, so a
  workspace-derived repo id containing `[` cannot corrupt rich's markup.
- C4 architecture diagrams now agree with the boot guard everywhere (25 MCP
  tools, groups 12/5/2/6; previously 22/24/9 across labels).
- Agent-integration package data now ships only template/script file types,
 keeping generated `__pycache__` bytecode out of sdists and wheels.
- The dashboard first-render budget test judges the 200ms SC-1 budget on the
  best of 5 fresh-app trials, so full-suite scheduler noise no longer fails it.
- Agent-suite benchmark docs report the modal est_tokens median (1,479 /
  99.7%) and scope the determinism claim to tool calls; estimated tokens vary
  by at most about 2% run-to-run.
- The AGENTS.md template `cairn install-agents` writes carries the current
  tool-layer names, matching the repository copy (parity test added).
- The oversized reserved-block pack test pins heuristic token costs, keeping
 it independent of the process-wide exact-tokenizer mode.
- `cairn build --repo` no longer crashes with an integrity error on any repo
  embedded with the default multivector pass: `_clear_repo` deletes the
  repo's `embeddings_mv` rows before deleting its symbols.
- `cairn doctor` no longer spawn-executes `command`/`args`/`env` read
  verbatim from workspace-owned registration config files: only an entry
  exactly in the shape `cairn install-agents` writes is probed, and any
  other shape degrades to a WARN naming the file.
- The doctor memory-staleness check degrades to a WARN when its
  `memory_refs` read fails, restoring the diagnostic's never-raises
  contract.
- CAIRN_ANN_BACKEND resolution lives in one shared helper, so the ANN
  index, doctor, dashboard, and MCP server agree on the empty-string
  opt-out.
- C4 containers-level diagram says tree-sitter ×15, matching the parser
  registry and the context level (was ×14).
- Incremental updates no longer cross-corrupt repos that share a
  repo-relative source path: every `files` lookup on the incremental path
  (`reindex_paths`, `_find_tracked_file_row`, derived-prestate capture) is
  scoped by `repo_id`, matching the `UNIQUE(repo_id, path)` schema.
- `cairn update` and the live watcher in git repos now index newly created
  (untracked) source files: the changed-file signal merges
  `git ls-files --others` with `git diff --name-only HEAD`, so the watcher
  no longer erases their `pending_sync` staleness markers either.
- One unreadable memory concept file no longer crashes every memory capture
  (`record_memory`, `cairn memory record`, session-end hooks): the
  supersession lookup skips concepts that fail to read instead of raising.
- The dashboard's settings POST actions reject browser cross-site form POSTs
  (mismatched `Sec-Fetch-Site`/`Origin`, 403) before touching config —
  loopback binding alone does not stop a web page from posting to the port.
- `cairn memory consolidate` unlinks the raw files it archives, so re-runs
  are idempotent instead of duplicating tribal/archived copies each time.
- The legacy yaml evaluation path routes `corpus: L4` queries to the L4
  retriever and emits the L4 report bucket (previously scored by the L5
  knowledge retriever and silently dropped).
- `get_callees` applies the same per-file `pending_sync` staleness check as
  `get_callers`, and `get_callees(structured=True)` carries the banner
  through its structured model instead of dropping it at validation.
- Compass quick-command facts suggest the Gradle build command only for
  repos that actually have a Gradle wrapper (`_template_body`'s dead
  parameters removed; `_mark_superseded`'s dead normalization store
  removed).
- Comment/docstring sweep: history tags (task IDs, spec-section and
  audit-finding references, PR/version stories) removed across the source
  tree per the mandatory comment rules; `init` and `build` share one
  progress-rail callback helper.
## [0.21.1] - 2026-09-21

### Added
- SCIP compiler-index support, redesigned as an opt-in edges-only overlay:
  a configured (or once auto-generated) `.scip` index contributes exact
  call/reference edges over the unchanged tree-sitter symbol graph —
  per-file authoritative, position-joined, per-document repo attribution,
  with a join-anomaly guard that retains tree-sitter edges observably.
  Seven-language run-once auto-generation registry (swift, java, kotlin via
  scip-java, typescript, python, go, rust) with `scip_gen_*` degradation
  records; `cairn import-scip` CLI and the `scip` config key; `[scip]`
  extra restoring the vendored protobuf stub; `stats` gains `edge_sources`
  and `exact_share_by_language`, build summary renders `scip: n edges (d
  disagreements)`; `cairn update` re-applies the configured overlay after
  reindexing (import-only, never a generation); `docs/scip.md` toolchain
  guide.
### Changed
- Transitive closure rebuilt as an in-memory level loop with a single write
  pass (byte-identical row sets, ~2× faster on cairn's own repo) and now
  enforced by a CI budget gate — ≤60 s wall / ≤512 MB peak at the 1000-file
  scaling point with 5× structural edges (measured 6.0 s / 228 MB), plus a
  ≤2 s budget for one incremental `maintain_transitive_closure` call at
  the same point, whose reads are scoped to the affected subgraph.
- `edges` table gains an additive `source` provenance column (NULL reads as
  tree-sitter); local commit gate's staged-files ruff honors
  `extend-exclude` via `--force-exclude`.
### Fixed
- Agent hook stdout stays protocol-clean: `post_edit` and `session_end`
  emit cairn/prose diagnostics to stderr instead of stdout (the calling
  agent parses Stop/PostToolUse hook stdout as JSON), and `session_start`
  routes digest subprocess failures to stderr so no error prose reaches
  the agent's context.
- The SCIP import's write phase is atomic: every fallible read completes
  before the first delete, and the deletes/inserts run inside a savepoint
  that rolls back on failure — a mid-import error can no longer commit
  orphaned per-file deletes that permanently stripped tree-sitter
  calls/references edges from already-processed files.
- SCIP `local` symbols resolve only against same-document definition sites
  (they are document-scoped by spec), instead of joining a same-named
  definition from an unrelated file.
- `_apply_scip_overlay` logs a failed config read like every other
  degradation instead of returning silently.
- `cairn import-scip` exits non-zero when no index document matches the
  graph (the workspace/db mismatch case that printed a normal-looking
  "0 edges" line), and the success line reports matched/skipped document
  counts.
- `scripts/regen_scip_pb2.sh` splices the generated stub at the detected
  header end instead of a hardcoded line number that could disagree with
  the accepted header range.


## [0.21.0] - 2026-09-17

### Added
- Bi-temporal memory: every memory carries `valid_from`/`valid_until`
  (additive `memory_validity` projection + concept extensions, one-time
  backfill); `recall_memory`/`cairn memory search` accept as-of dates;
  `cairn validate-paths --mark` expires stale-reference memories at build
  time with unique-successor links instead of deleting; `cairn memory
  timeline <symbol>` renders a symbol's memory history.
- Multi-agent memory coordination: `cairn memory share --agent <id>
  --symbols a,b,c` publishes a learning to other agents' recall; `cairn
  memory check` warns on other agents' recent symbol activity (7-day
  window); `search --agent` / `recall_memory(agent=...)` merge shared
  entries with attribution; sharing unused keeps single-agent behavior
  byte-identical.
- Security-aware blast radius: configurable taint sources/sinks (generic
  call-name defaults, `cairn.json` `taint` overrides), inter-procedural
  propagation over precise call edges (`--fuzzy` opt-in, depth-capped),
  `cairn taint --from --to` path tracing, and taint-path warnings in
  `explore` and `cairn blast` output.
- Closed review loop: `cairn review --base <ref>` emits a structured
  review-context pack (blast radius + memories + compass + wiki);
  `--pre-submit [--gate]` warns on mistake/pattern memories keyed to the
  diff; `--capture-event` records resolved review comments as draft-tier
  symbol-keyed memories; advisory `.github/workflows/review.yml` posts
  findings as PR comments from a committed seed bundle.
- `cairn pack --task <text> --budget <tokens>`: one-shot token-budgeted
  context block — semantic+lexical seed union, one-hop precise expansion,
  closure-gated centrality ranking, greedy budget fitting with per-class
  drop reporting, and per-symbol source/blast/compass/memory enrichment;
  deterministic, offline, no LLM. Bench `pack-fit-rate` arm: fit 1.00 at
  99.7% token reduction vs the grep baseline.
- Cross-repo federation: `federated_search` MCP tool (inventory is now 25
  tools) and `cairn federated-search` merge per-store results with
  per-repo attribution and rank-level RRF fusion (lexical fallback for
  embedding-less stores, named dropped-store states); `cairn ask
  --all-repos` composes per-repo answers; opt-in `--shared-embed` serves
  stamp-compatible stores from one embedding backend.
- `cairn bench --suite swe-bench`: deterministic (no-LLM) two-arm
  efficiency measurement over a pinned 50-instance SWE-bench_Lite subset
  (frozen manifest at a recorded HF revision; `datasets` rides the new
  `bench` extra); byte-identical reruns, hermetic `-m core` CI smoke;
  published medians: 84.6% tool-call / 99.0% token reduction vs the
  grep/read control, fresh-clone reproducible (resolve-rate intentionally
  out of scope for the deterministic arm).
- VS Code extension (`extensions/vscode/`, vsix package): zero-config
  adopt-or-spawn of the local dashboard server, status item with graceful
  degradation (unindexed/stopped-server states), hover blast radius,
  caller/callee code-lens counts, and a compass/memory panel — over frozen
  editor JSON routes (`/editor/symbol|file|status`) on the dashboard app;
  tag-triggered `extension-release.yml` builds the vsix and validates
  install + activation on a headless clean machine.
- Query-time freshness: every graph MCP tool and CLI query command probes
  `(size, mtime)` drift and reindexes changed files before answering;
  `CAIRN_NO_REFRESH=1` / `--no-refresh` and read-only stores answer from the
  stored graph with a probe-derived staleness banner (no `[watch]` extra
  required).
- `cairn blast` computes the reverse-edge blast radius of a git diff
  (working tree vs `HEAD`, or `--base <ref>` vs merge base) with
  text/markdown/mermaid/json renderers, precise edges by default (`--fuzzy`
  opt-in), innermost-symbol seeding by stored spans, and id-based traversal.
- `cairn map` (CLI + MCP `repo_map`): deterministic repo orientation —
  per-repo directory clusters with counts, in-degree hubs, global hotspots,
  explicit dropped counts; zero LLM.
- MCP `file_api`: signature-only symbol surface per file (kind, qualified
  name, synthesized signature, span; never bodies) with repo disambiguation.
- `cairn grep`: regex search over indexed files grouped by innermost
  enclosing symbol, ranked by in-edge coupling, with `-i`/`--fixed`/`--in`
  and explicit truncation counts.
- Wiki/compass pages preserve human-authored `## Notes` sections
  byte-identically across regeneration; the critic does not evaluate Notes
  content.
- `cairn viz --export FILE.html` writes a single self-contained HTML graph
  view (inline vis-network, no network assets).
- `cairn build --lsp`: opt-in pyright stdio pass upgrades uniquely resolvable
  ambiguous Python edges to `exact`; missing/failing server is a no-op with a
  notice; existing `exact` edges are never downgraded.
- Rust (`.rs`) indexing via a generic tree-sitter tier (pinned
  `tree-sitter-rust`); call edges stay `unresolved` (never `exact`).
- `discover_repos` optionally includes initialized submodules and nested
  repos (`include_nested_repos`, default off, prefixed repo ids); linked git
  worktrees seed an independent store from the main checkout then refresh
  drift.
- `cairn dataflow build --max-symbols N` caps the public symbols indexed per
  run; `CAIRN_DATAFLOW_MAX_SYMBOLS` sets the cap for every builder entry point
  (`cairn build`, `cairn sync`, `cairn dataflow build`). The partial-index
  warning names the env var and flag.

### Changed
- The `[ingest]` extra pins `onnxruntime<1.24` on Python 3.10 so
  `pymupdf-layout` resolves to an installable wheel set.
- Dataflow builds upsert rows in batches and compute the repo-keyed
  `cross_repo_deps` payload once per repo per run instead of once per symbol.
- CI test legs run the suite under pytest-xdist (`-n auto --durations=25`);
  PR legs run the Python 3.14 ceiling only — the full 3.10-3.14 matrix still
  gates every push to main. Eval-path tests pin the dep-free hash embedder,
  keeping the semantic model out of the retrieval loop.
- CI installs every job from the committed uv.lock via `uv sync` (the
  lockfile is the tested dependency set, not a fresh pip resolution), runs
  the full 3.10-3.14 matrix on merge-group entries as well as main pushes
  (merge-queue-ready), and sets per-job `timeout-minutes`.


## [0.20.2] - 2026-09-13

### Added
- `cairn stats` reports edge resolution shares (`exact` / `ambiguous` /
  `unresolved`) over the calls/references candidate pool.
- `cairn update` embeds changed files' symbols when a semantic backend is
  reachable, and reports deferred embeds when none is available.
- `cairn.json` committed at the repo root excludes vendored dashboard static
  chunks and benchmark datasource corpora from indexing.

### Changed
- `cairn embed` builds the multivector kinds (`name`, `docstring`) by
  default; `--no-multivector` restores single-vector builds.
- `reindex_paths` settles embed_symbols' buffered-batch degradation, keeping
  an open transaction from failing subsequent file legs or losing rows.
- Shared graph helpers (`_select_stale_symbols`, `_purge_embedding_rows`,
  `_repo_relative_path`) replace duplicated logic across the embedding and
  incremental paths.

## [0.20.1] - 2026-09-11

### Removed
- The SCIP compiler-index ingestion path: `cairn import-scip`, the
  `cairn.json` `scip` key, the `[scip]` extra (protobuf runtime), the
  vendored protobuf stub with its regeneration script, and the external
  indexer auto-generation orchestrator. Indexing is tree-sitter-only for
  every language; a stale `scip` key in `cairn.json` is ignored like any
  other unknown key.

### Added
- Parser-emitted binding signals for all fourteen languages: import
  aliases (`imports.local_alias`), definition arity (`symbols.arity`),
  call arity, and receiver types for the nine parsers that previously
  emitted none (python, c/cpp, csharp, dart, js/ts, objc, swift). The
  resolver consumes them: a bare call through a local import alias
  resolves exact, and same-named overloads split by argument count when
  exactly one arity matches. Receiver-typed lookups that collide across
  same-named types now narrow by same-file and fall through the tier walk
  instead of degrading to ambiguous. Intra-workspace exact share rises on
  the measured corpora (self 0.2248 → 0.2429; ds2/attrs 0.6546 → 0.6781)
  with retrieval ground truth unchanged (558/558 + 234/234).

## [0.20.0] - 2026-09-10

### Added
- The dashboard graph tab draws the whole picture instead of an empty
  canvas whenever a scope's filter is blank:
  - `symbol` and `impact` scopes with no focal name render the
    workspace overview — the most-connected symbols on one canvas,
    ranked by degree (fan-in + fan-out), capped at 50 symbols and 100
    edges, tests excluded by default with the Include-tests toggle
    opting back in, vendored/minified assets never candidates, and
    edges deduplicated on `(source, target, kind)`. Metadata reports
    `tests_included`, `truncated`, and `vendored_excluded` so a
    count at the cap is visibly truncated. A focal name still draws
    that symbol's neighborhood; a name that matches nothing still
    renders the empty state.
  - The `repo` scope with no repo id buckets every repo in the store,
    capped at 30 buckets with an honest `truncated` flag in metadata.
- The MCP `visualize_graph` tool rides the same viz layer: module
  diagrams include their real internal edges, and `format="json"`
  output for the repo scope carries the `truncated` field.
- The dashboard sidebar's Database item has an icon (hard-drive glyph)
  like every other nav view; a source-pinned test fails if a future
  nav view ships without a glyph.

### Fixed
- The dashboard's workspace selector names the launch workspace (e.g.
  `polaris (launch)`). The selector's no-selection option serves the
  launch store — the dashboard process's own db — so the label shows
  which workspace every view queries by default. The generic
  `Launch workspace` label applies only to custom `--db` paths outside
  the store registry.
- Module- and symbol-scope edge queries apply the kept-node target
  predicate in SQL before the 100-edge cap, so the cap lands on real
  internal edges and the rendered edge set is stable across scans.

## [0.19.1] - 2026-09-10

### Added
- Relationship-kind enrichment across extraction and display. The graph's
  canonical edge-kind vocabulary is now `calls`, `extends`, `implements`,
  `embeds`, `with`, `references`, `decorates`, `imports`, `contains`.
  - Python base classes emit `extends` (was `implements`); decorators emit
    `decorates`; signature type annotations emit `references`. Swift splits
    a class's first inheritance target to `extends` (the superclass) from
    protocol conformances (`implements`). Go struct/interface embedding
    emits `embeds`. Kotlin type annotations emit `references`.
  - Every build synthesizes one `module` symbol per file (dotted
    repo-relative qualified name), derives `contains` edges for nesting
    (module → top-level, parent → nested), gives module-level code an edge
    owner, and materializes `imports` module-to-module edges from the
    imports table by longest-suffix path matching (ambiguous and external
    imports are skipped). Incremental syncs refresh the affected repo's
    `imports` edges.
  - The dashboard graph canvas colors and dash-patterns edges by kind from
    new `--edge-*` theme tokens, renders an edge-kind legend whose chips
    filter whole kinds, and the symbol/neighbors/inspect views pass the
    stored edge kind through verbatim (previously every edge rendered and
    labeled as `calls`).
  - Resolution semantics preserved: module symbols are excluded from the
    resolver's candidate indexes (a file named after its single class
    would otherwise make same-name references ambiguous), `embeds` joins
    `extends`/`implements` in the receiver-dispatch ancestor index, and
    the new kinds stay outside `STRUCTURAL_EDGE_KINDS` so impact/trace
    radius is unchanged. Requires a rebuild (`cairn build`) to take
    effect. The DS-v2 ground-truth seal's recorded per-corpus build
    facts are re-pinned to the new deterministic counts (558/558
    expectations and tree_hash pins unchanged).

### Fixed
- The doc-link completion gate now confines proposed edges to the
  completing task's island members: a result naming an existing doc
  outside `facts.members` is rejected with no writes (the task stays
  in-progress and re-completable), instead of writing `kind: inferred`
  edges between arbitrary knowledge docs.

## [0.19.0] - 2026-09-09

### Added
- The dashboard gained a `/knowledge` catalog over the ingested
  knowledge docs: every stored doc lists exactly once with its family
  (decision / spec / workflow / business-rule), status, related-doc
  count (from the derived `knowledge_edges` index), tags, and last
  update. Family/status/tag filters morph-swap the results region as
  htmx fragments (no page reload), rows link wholesale to
  `/knowledge/{family}/{slug}` — a detail page rendering the doc's
  title, badges, and markdown body (relationship panel follows in the
  next knowledge view) — an empty workspace renders an explicit
  empty state naming `cairn knowledge ingest`, and a store predating
  the relationship index still catalogs with zero link counts. The
  sidebar's Knowledge section leads with the catalog entry, the landing
  grid carries a Knowledge card, and the command palette offers both
  the catalog and a palette-only Knowledge Graph destination.
- The `/knowledge/{family}/{slug}` detail page gained the relationship
  surfaces: a supersede chain widget (ordered oldest -> newest, each
  member linking its detail page, the hop labeled with its relation and
  a direction arrow, the viewed doc highlighted), a relationship panel
  grouping every stored neighbor row under its relation with a kind
  badge (`extracted` / `inferred` / `derived` — the same tuples
  `cairn knowledge related` prints; inferred wears a dashed badge), an
  explicit empty state for docs with no relationships, linked code refs
  with their kind and per-ref resolution status (symbols deep-link into
  the graph), and ingest provenance — source repo/path and the doc's row
  in the workspace's staged `.cairn/ingest-outbox/manifest.json`, or an
  explicit note when a doc was added directly to the store. A store
  predating the relationship index renders empty panels, never an error.
- The dashboard gained the `/knowledge/graph` relationship canvas (the
  palette's Knowledge Graph destination, linked from the catalog):
  every stored doc is a node and every indexed relationship a directed
  edge drawn exactly as stored — a supersede pair reads as the two-way
  link ("supersedes" on the newer doc, "superseded-by" on the older)
  the related CLI and the detail panels report, with edges carrying
  their `relation` + `kind` so inferred links render dashed and
  extracted/derived links solid. The legend doubles as the filter:
  kind/relation chips toggle whole edge groups client-side (no reload,
  no refetch), the counts line tracks the visible share, and a node
  click fetches the doc's inspect fragment (`/knowledge/graph/inspect`)
  into the side panel — identity, relationships with kind badges, and
  the full-detail link. The canvas re-themes live via the shell's
  `cairn:theme-changed` broadcast and drops physics under
  `prefers-reduced-motion: reduce` (the /graph machinery's conventions).
- Vendored Mermaid 11.17.2 (`mermaid.min.js`, MIT) as the dashboard's last
  external asset: the wiki detail view now loads it from `/static/` via a
  lazy dynamic `import()` that ships only on pages holding a mermaid fence
  (replacing the jsDelivr CDN import), so fence-free wiki pages make no
  mermaid request and the dashboard is fully offline at runtime. Fences
  render explicitly via `mermaid.run()` after the late import (startOnLoad
  off), with the code block kept as the no-JS/unavailable fallback.
- The dashboard serves its own icon: the shell head links the vendored
  `favicon.svg`, and the conventional `/favicon.ico` path serves the same
  file, so the browser's automatic icon probe is a 200 instead of a 404
  on every page load.
- The `/graph` symbol inspect panel loads as an htmx fragment: the
  node-click fetch rides `htmx.ajax` (the `HX-Request` header keys the
  route's fragment branch) and swaps the server-rendered panel —
  identity, callers, callees, impact with affected tests, neighbor rows
  deep-linking into the symbol-focused view — into `#graph-panel` with
  no page navigation (sidebar/topbar persist by node identity). A stale
  response from an earlier selection is cancelled at `htmx:beforeSwap`;
  requests without the header keep the JSON payload. The
  `/knowledge/graph` inspect fetch rides the same `htmx.ajax` seam.

### Changed
- The graph and database canvases re-theme live through CSS variables.
  The per-kind node palette moved from hardcoded JS color tables into the
  theme blocks as `--kind-*` tokens, and the shell broadcasts a single
  `cairn:theme-changed` event on a theme flip (one `data-theme` observer
  app-wide, in shell.js); both canvas scripts re-read every color through
  the getComputedStyle token proxy on that event, so toggling the theme
  re-colors the live canvas in place — no reload, no new graph requests.
- The /graph physics simulation is disabled under
  `prefers-reduced-motion: reduce` — JS-driven motion the CSS media
  query cannot reach. The graph then lays out on the deterministic
  spiral (a static constellation, no stabilization animation), and the
  canvas zoom/fit controls skip their eased animation.
- The dashboard's list views filter and live-refresh through htmx
  fragments. Filter forms on `/history`, `/tasks`, and `/wiki` are htmx
  triggers (`input changed delay:300ms`; the tasks select on `change`)
  that morph-swap only the results region — no page navigation, the URL
  and in-progress filter input are untouched, and the form lives outside
  the swapped region so a swap can never destroy a field. The
  `#refresh-region` live refresh on `/history`, `/tokens`, and `/chains`
  is now an htmx poll (`hx-trigger="every 5s"`): each cycle re-fetches
  the view's `HX-Request` branch as a cheap region fragment and
  alpine-morphs it over the region in place, replacing the old
  full-page re-fetch/DOMParse swap; the live chrome (state word, pause
  toggle, disconnect banner) is driven from the htmx event lifecycle —
  pause refuses the poll's request via `htmx:beforeRequest` while the
  timer keeps its schedule, and window scroll is re-anchored around each
  swap. The same routes serve full page or fragment from one handler
  via the `HX-Request` header. The command palette is a native
  `<dialog>` element driven by an Alpine
  component: `showModal()` provides the focus trap and Esc-to-close, and
  focus returns to the launching element on every close path. Rows come
  from the same two sources as before — the server-rendered seed JSON
  draws the initial list, and typing fetches filtered rows as an htmx
  fragment from the new `/palette/results` route (the same view/workspace
  seed composition plus the `/graph/suggest` symbol data function, with
  the selected store riding the request). Keyboard behavior is
  unchanged: Ctrl/Cmd+K toggles, arrows move the active row, Enter
  navigates.
- Accessibility pass over the dashboard shell and views. Keyboard focus
  is always visible: the global `:focus-visible` ring (2px accent
  outline) stands everywhere, the shared filter-bar inputs keep the ring
  alongside their focus tint, the palette search input carries an inset
  ring (the card clips an outward one) plus an `aria-label`, and no
  stylesheet rule removes the focus outline. Every icon-only button
  exposes a non-empty accessible name (theme toggle and sidebar collapse
  already flip their labels with state), pinned by a hermetic sweep over
  all fourteen main views. `prefers-reduced-motion: reduce` collapses
  motion to ~zero — transitions/animations run at 0s, smooth scrolling
  stops, the live-refresh pulse stops outright — while toggles, palette,
  and htmx swaps behave as before. The shared table macro's real table
  semantics (`thead`/`tbody`, `<th scope="col">`) are pinned by test.

### Added
- Vendored the dashboard's interaction stack as static assets (zero CDN,
  zero build step): htmx 2.0.10 (`htmx.min.js`, 0BSD), Alpine.js 3.17.1
  (`alpine.min.js`, deferred, MIT), its morph plugin (`alpinejs-morph.min.js`,
  MIT), and the `alpine-morph` htmx extension (`alpine-morph.js`). The shell
  loads all four from `/static/` with the `?v=` cache-buster, runs htmx with
  `allowEval` disabled via the `htmx-config` meta, and ships the
  `[x-cloak] { display: none }` rule so Alpine-managed DOM never flashes
  pre-init. Route handlers gain the `is_hx_request` seam (the `HX-Request`
  header) for serving full pages vs fragments from one route.

### Added
- `cairn knowledge list --json` emits one machine-readable row per
  document — `concept_id` (bare bundle-relative id), `title`, `doc_type`,
  `doc_status` — so callers and validators can pin document ids without
  `search --json` or sqlite. Human output and the `--type`/`--status`/
  `--tag` filters are unchanged.
- Dangling relationship pointers are surfaced instead of silently
  skipped: a declared `relates_to` pointer matching neither a knowledge
  concept id nor a recorded resource path warns by name — in the ingest
  dry-run output (before any write, checked against the store plus the
  staged run), in `knowledge ingest --ingest` output (from its post-write
  index rebuild), and in `cairn knowledge rebuild` output. The pointer
  stays in the frontmatter (the durable record) and still never reaches
  `knowledge_edges`; relationship-free documents ingest and embed exactly
  as before, and the `knowledge ingest` flag set and the 22-tool MCP
  surface are unchanged.
- Island detection behind the LLM task queue: connected components over the
  `knowledge_edges` doc graph surface pair-units detached from the corpus —
  two-doc components and id-ordered singleton pairs — and queue one
  `doc-link` task per pair via `knowledge ingest --ingest` and `cairn
  knowledge rebuild`; task facts carry the member concept_ids and titles,
  and queueing is deduped per member set so re-runs never duplicate tasks.
  Completing a `doc-link` task through `cairn task claim`/`task complete
  --result-file` is gated by a deterministic critic that verifies every
  proposed edge references existing knowledge concept_ids. A valid result
  is written back as `kind: inferred` `relates_to` entries on both docs'
  frontmatter (`supersedes` mirrors to `superseded-by`) and, through the
  index rebuild, as `kind: inferred` `knowledge_edges` rows. A completion
  referencing a nonexistent concept_id is rejected with no writes: the task
  stays in-progress and re-completable, and the rejection names the invalid
  reference. New `cairn knowledge islands` verb lists islands and their
  task state (read-only).
- Stored-edge search expansion: `search_knowledge`'s related-doc expansion
  reads the `knowledge_edges` relationship index instead of recomputing
  tag/module overlap at query time. Neighbors connected by `extracted` or
  `derived` edges surface with a >=50%-of-parent-score boost (both edge
  directions, one entry per neighbor, still respecting each doc's own
  lexical hits and visibility); `inferred` edges never boost — low-trust
  links do not elevate a doc beyond its own merit. Stores without a rebuilt
  index simply get no expansion.
- Doc-to-code reference verification at ingest: backticked file paths and
  symbols in a staged document's body resolve against the L1 graph via
  `cairn.refs` (`file_exists`/`symbol_exists`, the wiki verified-sources
  pattern); only resolvable refs are stored — as `{ref, kind: file|symbol,
  verified: true}` entries in the promoted concept's OKF `verified` family
  and, through the post-ingest rebuild, as `knowledge_doc_refs` rows. Bogus
  refs appear nowhere; docs without resolvable refs gain no `verified`
  family. `add_document` gains an optional `verified_refs` parameter and the
  ingest report/CLI output carries a `verified_refs` count.
- Derived knowledge-relationship index: `knowledge_edges(doc_id, related_id,
  relation, kind, provenance, created_at)` and `knowledge_doc_refs(doc_id,
  ref, ref_kind, verified)` tables (additive, idempotent schema) rebuilt from
  the OKF bundle by `cairn knowledge rebuild` and automatically after
  `knowledge ingest --ingest`. Declared `relates_to` pointers index as their
  declared relation/kind (bare concept-id, path-shaped, and source-path
  pointers all resolve; unresolved pointers stay frontmatter-only); doc pairs
  sharing tags or `affects_modules` materialize symmetric `kind: derived`
  edges; `sources`/`verified` entries with a `ref` become `knowledge_doc_refs`
  rows. Rebuilds are idempotent — unchanged bundles reproduce identical table
  contents including `created_at` stamps. `normalize_doc_id` (in
  `knowledge/store.py`) is the single id-normalization point for the rebuild
  and later CLI/dashboard consumers.
- ADR supersede-chain detection at ingest: `decisions/`/`adr/` documents
  with `NNNN-` numbered filenames gain `supersedes` / `superseded-by`
  relationship entries from body or status-line markers ("Supersedes
  ADR-0001") with no explicit frontmatter; both directions are written
  (new doc supersedes, old doc superseded-by), resolution stays within
  one ingest run and directory family, and unresolved or self-referential
  markers are dropped rather than staged as dangling pointers.
- Author-declared document relationships survive ingest: the source parser
  keeps unknown frontmatter keys on `ParsedDoc.extensions` instead of
  discarding them; `relates_to`/`supersedes`/`superseded-by` frontmatter
  normalizes into a `relates_to` extension (`{concept_id, relation, kind}`,
  kind defaulting to `extracted`) that rides the staged OKF file, the
  dry-run manifest row, and the promoted `.knowledge` frontmatter;
  `add_document` gains an optional `relationships` parameter; dry-run
  `cairn knowledge ingest` output lists each staged doc's relationships
  before `--ingest` writes anything.
- Tribal-memory loop closure: `explore` surfaces a tribal-memory section
  (≤3 entries, title + "How to apply" line) and records `memory_refs` rows
  for rendered memories; `session_start` hook emits the top tribal-memory
  digest once per session; `post_tool_failure` captures mistake memories on
  the second occurrence of a normalized failure signature
  (`memory_failure_signatures` table + `cairn memory record
  --recurrence-key`) and joins the installed hook set; `capture_memory`
  force-routes session-bookkeeping-shaped content to the 7-day `raw` tier;
  `session_end` reads the Claude Code `transcript_path` JSONL and queues
  `memory-extract` (the capture path was previously unreachable); memory
  scoring drops the constant `critic_score`/`authority` terms and
  renormalizes the five live signals; new L4 eval level (recall@k/MRR for
  `search_memory`) and a `cairn doctor` `memory_staleness` check WARNing on
  write-only tribal memory; six memory lifecycle tools leave the MCP
  surface (28 → 22 tools) remaining available via `cairn memory` CLI verbs
  (`cairn memory demote` gains `--db`).

### Changed
- Dashboard views restyled onto the token system end to end: every view's
  repeated markup renders through shared Jinja macro libraries
  (`_table.html` data tables + empty states, `_filters.html` filter forms
  carrying the hidden store field, `_cards.html` stat tiles + titled
  cards), so table, filter-row, and summary-tile markup is identical
  across views, and the legacy `graph-controls` form class is retired for
  `filter-bar`. The pre-token alias vars are deleted: templates, the
  scripts' `cssVar()` reads, and component CSS resolve the ladder names
  (`--bg-0..3`, `--line-1/2`, `--text-1..4`, `--accent-hover`) directly —
  inputs, chips, and floating controls sit on `--bg-2` over `--bg-1`
  panels. Controls reach final density — `--control-h` 30px with 13px
  text, 1.2 line-heights, and matched paddings on filter inputs, selects,
  submit buttons, the workspace selector, the palette button, and the
  live pause pill — and data tables densify to ~33px rows at the 13px
  base. The chains view's inline style block moves into the stylesheet
  under the same tokens.
- Dashboard design tokens, dark-first: the stylesheet's theme layer is a
  near-black surface ladder (`--bg-0 #08090a` … `--bg-3 #18191a`), 1px
  hairlines (`--line-1/2`) instead of drop shadows (panels, dropdowns, and
  the topbar carry no box-shadow — elevation is a surface step plus a
  hairline), a text ramp (`--text-1..4`), one indigo accent
  (`--accent #5e6ad2`, `--accent-hover`), and status colors (`--ok/warn/err`)
  in the first variable block, with `[data-theme="light"]` carrying the
  light ladder (`#ffffff` page, `#f7f8f8/#f2f3f4/#ececee` surfaces,
  `#17181a` text) and `[data-theme="dark"]` restating the dark defaults;
  both theme blocks redefine every token and set `color-scheme`. Constants
  gain spacing (4/8/12/16/24), radius (4/6/10/14), and 13px-base type
  scales on the system font stacks. Theme resolution is unchanged: the
  inline pre-paint script still resolves stored choice → OS preference →
  dark, and no `prefers-color-scheme` media query exists in CSS.
  Pre-token component var names (`--bg`, `--surface`, `--border`, …) map
  onto the ladder until views restyle onto the token names directly. The
  theme test pins the new contract: first block holds the dark tokens and
  nothing else, both theme blocks redefine every token, no system-color-
  scheme media query.
- Wiki two-kind contract: the wiki's two stored kinds have disjoint,
  structurally separated purposes — the plan manifest records pipeline
  intent only (identity, seeds, input hash, task linkage, queue attempts;
  schema `cairn-wiki-manifest-3` with v2/v1 manifests migrating on load),
  while promoted `Wiki-Article` concepts remain the sole record of what
  exists (body, sources, provenance sha/task id). All lifecycle state is
  derived at read time by the new `cairn.wiki.lifecycle` module (one
  promoted-check implementation instead of five), the dashboard and CLI
  expose derived state only, staleness never verdicts on pages without
  content, completions write `done` only after the critic verdict (a
  critic failure leaves the task re-completable — no more queued-forever
  zombies), wiki-page tasks are keyed by the qualified `{repo}/{page_id}`
  resource (repos can share page ids), enrichment no longer blocks
  generation or snapshots page bodies into task facts, and the ungated
  deterministic reports left the wiki search surface (renamed
  `Architecture-Report` under `reports/architecture/`). The wiki is the
  agent-facing knowledge surface for the whole workspace — code or
  documents — searchable via `search_knowledge`/`ask_compass` and
  explorable in the dashboard. First generate after upgrade re-queues all
  pages once (the input-hash recipe now covers `source` and document
  seeds); in-flight legacy tasks complete normally.

### Fixed
- The /history tool filter narrows rows again: the filter matched the
  stored `tool_name` column exactly, but CLI rows are stored namespaced
  (`cli:<command_path>`, e.g. `cli:cairn build`), so every non-empty
  value a user types — including the bare family (`cli`) — matched
  nothing and rendered "No matching calls" while the session filter
  worked. The filter is now a literal prefix match on the stored value
  (exact = the whole value), so both the family and the full stored name
  narrow rows, wildcard characters (`%`, `_`) in a typed value match
  literally, and the `.csv`/`.json` exports ride the same semantics.
  No-match values still render the empty state, never an error.
- The settings page annotates its numeric knobs (timeout, server batch)
  with "leave empty to keep the current value", making the blank-submit
  no-change behavior visible instead of silent.
- The suite-wide hermetic test fixture re-points cairn.paths' import-time
  stores-root bindings (`CAIRN_HOME`, `REGISTRY_FILE`, `SHARED_LIB` along
  with the already-patched `CONFIG_FILE`) into the per-test sandbox. paths
  consumers read these module attributes at call time, so unpatched, tests
  running on a developer machine rendered the real `~/.cairn` stores into
  dashboard pages (store switcher, `/workspaces`) and a workspace
  registration wrote the real registry; renders and writes now enumerate
  and land only in the test sandbox. A regression test pins the contract:
  rendered dashboard pages carry exactly the sandbox's store keys.
- `relates_to` basename pointers resolve only a UNIQUE resource match: a
  pointer like `target.md` whose basename matches several promoted
  resources (`docs/target.md`, `archive/target.md`, …) previously
  resolved to the single shortest one, indexing a wrong-but-existing
  edge with no warning. Now nothing is picked — the pointer indexes
  nothing and surfaces through the dangling-warning channel (ingest
  dry-run, `knowledge ingest --ingest`, `cairn knowledge rebuild`) as an
  `ambiguous pointer` naming the candidate paths. Unique-basename
  pointers, exact resource paths, and concept-id pointers resolve
  exactly as before.
- The knowledge-ingest count verify leg compares the post-write store
  against the full expected population (`pre_existing + accepted -
  overwritten`, with `add_document` writing over existing docs in
  place), so an incremental `knowledge ingest --ingest` into a non-empty
  store — new documents added, or the same documents re-ingested —
  verifies and exits 0 exactly like a first-into-empty run. A dropped
  write still fails the leg, and standalone pre-write `verify_manifest`
  use keeps comparing the batch alone against the store as it stands.
- Re-ingesting a document preserves its promoted `kind: inferred`
  `relates_to` entries: the ingest executor merges the existing
  frontmatter's critic-approved doc-link entries into the rewritten
  concept (declared source entries first, deduped on
  `(concept_id, relation, kind)`), so the durable record — and the
  rebuilt `knowledge_edges` rows — keep approved LLM links across
  re-scans.
- `relates_to` pointer resolution tries resource-prefixed forms: fed
  documents promote `workspace/<relpath>` resources, so a bare
  repo-relative pointer (e.g. `docs/adr-0001-postgres.md` or a sibling
  fed file's name) resolves through its prefixed resource and indexes as
  a declared edge — in the rebuild and in the ingest dry-run alike —
  instead of dangling silently; genuinely unresolvable pointers still
  warn by name.
- CLI (`cairn dataflow lookup`): the subcommand registers under its documented
  name (Click had derived `dataflow-lookup` from the function name, so the
  documented `cairn dataflow lookup` form was not invokable); the shipped
  `impact_guard.py` skill helper and its eval rule call the corrected name.
- Agent install (droid): `droid mcp add` matches the documented stdio
  shape (the full server command as one argument, `--type stdio`) and
  pins a non-default home via the CLI's `--env` flag (replacing the
  "no verified env mechanism" warning). A non-zero CLI exit is reported
  as a WARNING naming the exit code and stderr, and falls back to the
  `.factory/mcp.json` file registration; `droid mcp remove` reports
  non-zero exits instead of staying silent. The user-scope
  registration file (`~/.factory/mcp.json`) is now read by
  `check_installed` and the doctor's registration audit, matching the
  other clients' global configs.
- Agent install (`install-agents --scope global`, Claude Code): the
  `claude mcp add` registration places `-e` entries before a `--`
  separator so server commands carrying flags (the
  `python -m cairn.cli.main` fallback) register instead of being
  rejected as unknown options, and a non-zero CLI exit is reported as a
  WARNING naming the exit code and stderr instead of a success note.
  The user-scope registration file (`~/.claude.json`) is now read by
  `check_installed` and the doctor's registration audit (env-staleness
  check + spawn probe), matching the other clients' global configs.
- Server boot (`cairn serve` / MCP stdio): non-actionable third-party
  output suppressed — HF Hub unauthenticated-request warnings, MCP
  pre-initialization request warnings, model-loading progress bars.
  Errors still surface.
- Compass critic file refs (`refs.file_exists`):
  - directory paths resolve (`app/adk`): a directory is valid iff an
    indexed file lives under it
  - repo-qualified refs (`repo/app/adk`) re-validate within that repo
  - LIKE wildcards in refs are escaped
  - inherited by every consumer (critic, memory scoring, wiki
    sources/refine, task gate, workflow validation)
- Compass module resolution (multi-repo workspaces):
  - module matching is segment-anchored; no substring matches
  - bare names resolve via the repos containing them; ambiguity raises a
    `--repo` hint instead of mixing repos
  - `repo/module` paths normalize to repo-relative; all generation paths
    (deterministic, LLM, task queue) produce one concept identity
  - cross-dep sources are repo-scoped; a same-named directory in another
    repo is a cross-module target (repo-qualified label)
- Dashboard `/database` view:
  - sqlite-vec internals (`vec_*`, `vecmv_*`) are excluded
  - unintrospectable tables are skipped and reported (banner), never
    fatal
- Knowledge relationships hardening:
  - the `knowledge_doc_refs` rebuild dedupes on its `(doc_id, ref,
    ref_kind)` primary key keeping `verified=max`, so a ref carried by
    both the `sources` and `verified` families with differing flags
    indexes once instead of crashing the rebuild (which runs after
    every `knowledge ingest --ingest`)
  - a `doc-link` completion proposing zero edges is rejected ("no
    proposed edges found") with the task left in-progress and
    re-completable; empty/heading-only results can no longer promote
    vacuously and permanently cover an island
  - ingest staging accepts any `Iterable` of entries (generators
    included) and the manifest serializes non-JSON extras (e.g. YAML
    date values) via `default=str` instead of crashing the dry run
  - `supersede_chain` documents its linear-chain assumption and asserts
    the queried doc's membership in the result
- Built wheels ship the dashboard's whole asset tree: the package-data
  glob for `static/` is recursive (`static/**/*`), so nested asset
  subtrees reach wheel installs — a flat `static/*` omitted every file
  below the top level (the vendored mermaid chunk tree among them), and
  on a wheel install each chunk import 404'd, silently degrading wiki
  fences to code blocks. A packaging-coverage test replays setuptools'
  glob matching over `templates/` and `static/`, so a data file the
  globs miss fails the suite instead of surfacing as a runtime 404 on
  installs.
- `/history` polls hold the active page: the polled region bakes its
  `before`/`after` cursor into the poll URL at render time, so a
  cursor-paged slice re-renders itself across the 5s poll cycles instead
  of silently reverting to page 1 (filters still ride the form's live
  fields, and a filter change still resets paging).
- htmx back/forward history restores (`HX-History-Restore-Request`)
  render the full page rather than a region fragment: htmx stamps
  `HX-Request` on restores too, so every fragment-branched route would
  otherwise serve a bare region to a restore once any view adopts
  `hx-push-url`. The shell's script-order test also pins the full load
  sequence — htmx core, alpine-morph extension, morph plugin, Alpine
  core.
- `/favicon.ico` answers a missing vendored icon with 404 instead of an
  unhandled 500.
- **`cairn build` exits non-zero when it produces no store.** A build
  whose persist phase had nothing to write (a workspace with no
  indexable files) left the db's parent directory uncreated, the
  derived-index open then failed with `store parent directory does not
  exist`, and the failure surfaced only as a `dataflow skipped` note in
  the summary panel while the command still exited 0 — scripting keying
  on the exit code for "the store exists" saw a silent skip. The
  no-store outcome now fails the command with a named error and exit 1;
  a build over an openable store is unchanged.
- `/knowledge` out-of-vocabulary filter values fall back to no filter,
  matching the `/tasks` `/memory` `/wiki` convention (and the route's
  documented contract): a `?family=`/`?status=` value the selects can't
  offer previously rendered a filter-empty results region while the
  select read `all`. The vocabulary is the classifier's families / the
  doc statuses, each unioned with what the corpus actually contains, so
  a doc under a custom type stays reachable from the filter.
- The `/knowledge` archived status badge renders in the warn palette
  like its sibling statuses instead of the unstyled base badge, and the
  doc-detail provenance payload drops an `origin` key no template read.
- The graph canvases' inspect fetches abort their superseded
  predecessors (`htmx:beforeSend` carries the live xhr) instead of
  letting stale responses complete in the background, and the dead
  `htmx:timeout` listeners are gone — htmx fires that event only with a
  configured timeout, which no request in the dashboard sets.
- A wiki manifest whose `pages` section is not a mapping (e.g. a list
  from an external edit) fails with a clear `ValueError` naming the
  expected `{repo}/{page_id}`-keyed mapping instead of a bare
  `AttributeError` from row normalization. The wiki commands that read
  the manifest (`status`, `retry`, `export`, `enrich`, and
  `generate --llm`) report it as unopenable — one stderr line naming the
  problem, exit 1, no traceback — and the dashboard's `/wiki` catalog
  and page views render an explicit unreadable-manifest state naming
  the problem instead of a 500.

## [0.18.0] - 2026-09-02

### Added
- Dashboard database view (`/database`, System section): the store's
  schema rendered as an interactive relationship graph on the same
  vis-network canvas as the Graph view — tables are nodes sized by row
  count, solid edges are declared foreign keys, dashed edges are
  `*_id` references implied by column naming (a column already covered
  by a declared FK is never re-inferred), internal `sqlite_%`/FTS shadow
  tables are excluded, and selecting a node opens a side panel with the
  table's columns, types, and incoming/outgoing references. Theme flips
  re-color the live network.
- Dashboard Memory view categorization: a Type filter pill row
  (all · decision · pattern · mistake · workaround) above the table,
  mirroring the Wiki catalog's state filter — `?type=` narrows the list
  server-side before the newest-first limit applies, an
  out-of-vocabulary value silently falls back to the unfiltered page,
  the active pill renders highlighted, and the empty state names the
  category when a filtered type has no records.

### Fixed
- Dashboard alignment: every `.graph-controls` row (graph filter bar,
  settings embedding config, history/tasks/wiki filters) now renders on
  one baseline — selects, text/password/number inputs, and submit buttons
  share a fixed control height (their differing intrinsic widget heights
  previously sat raggedly under the rows' bottom alignment), checkbox
  toggles render as one centered line instead of stacking the checkbox
  above its caption, and inline status chips (env-pin markers, the API-key
  state) meet the same bottom line as the controls they annotate. Data
  tables no longer collapse under width pressure: timestamp cells hold
  one line instead of wrapping mid-string at their hyphens, and long-ID
  `code` chips (memory IDs, history sessions, task IDs/resources) cap to
  one ellipsized line with the full value on the `title` tooltip instead
  of being squeezed to a one-glyph sliver by the auto table layout.

### Changed
- Dashboard sidebar: the collapse control and theme toggle are icon-only
  square buttons — a chevron that flips with the collapse state, and a
  sun/moon glyph showing the theme the button switches to (sun while
  dark, moon while light). The visible text is gone; the accessible
  name and tooltip state the action ("Switch to light theme" /
  "Collapse sidebar") and stay in sync in both states.

## [0.17.0] - 2026-09-02

### Added
- Dashboard shell: a global workspace selector in the topbar of every view
  (server-rendered from the store registry, populated stores only, labeled
  by workspace path) — switching rewrites the `?store=` param on the
  current URL and reloads, so the tab stays and every view re-renders on
  the selected workspace, with the existing localStorage stickiness
  re-persisting the choice; a `Ctrl/Cmd+K` command palette searching
  views, workspaces, and live symbol suggestions through the same
  `/graph/suggest` endpoint the graph typeahead uses; and a collapsible
  sidebar (persisted pre-paint like the theme) with the nav grouped
  Explore / Knowledge / Activity / System — Workspaces still leads
  ungrouped — rendered from one `NAV_SECTIONS` source shared with the
  palette so the two can never drift.

- Dashboard wiki navigation: canonical repo-qualified page URLs
  (`/wiki/{repo}/{page_id}`) fix the multi-repo collision where every
  repo's `overview` page but one was unreachable — the old one-segment
  URL survives as a 307 redirect carrying the selected store. The catalog
  groups pages by repo with state-filter pills and a search box
  (title/page-id/description); detail pages carry a breadcrumb, an
  in-page table of contents (heading anchors emitted by the renderer,
  h2/h3 outline provably matching them), prev/next links walking the
  repo's promoted pages in plan order, and graph cross-links — inline
  markdown links render under a strict scheme allowlist
  (`http(s)://`, `/`, `#`; `javascript:`/`data:` stay literal text) and
  backticked refs the page itself vouches for (frontmatter sources plus
  plan seeds, both already graph-verified by the critic gate) link into
  `/graph?scope=symbol&focus=…` with the selected store riding.


### Changed
- Dashboard visual redesign ("Terrain"): the GitNexus teal tokens give
  way to a warm sandstone light mode, deep ink-brown dark mode, and a
  burnt-amber primary — same token names in both theme blocks, so the
  pinned theme contract holds unchanged. Component pass: transparent
  table headers with a strong rule, monospace code chips, the active nav
  item carries an accent inset bar, and the new wiki surfaces (catalog,
  article prose at a 46rem measure, TOC rail, pager) get their styles.


### Fixed
- Dashboard forms silently dropped the selected workspace: GET filter
  forms (history/tasks/graph) lose the action URL's query string on
  submit and the settings POST actions carried no store at all, so
  applying a filter or saving settings on a selected store reverted to
  the launch store one hop later — and for the POSTs, the stickiness
  redirect could land back on a POST-only route (405). Every form now
  carries a hidden store input and `settings_save` resolves the body
  store through the same validation seam.


## [0.16.3] - 2026-09-02

### Added
- Wiki trust context and outward surfaces: every promoted wiki page now
  records the workspace HEAD commit sha it was generated at (in the
  concept's extensions and the manifest row), and both `cairn wiki status`
  and the dashboard wiki views compare it with the repo's current HEAD —
  `fresh` when they match, `stale` when both are present and differ,
  `unknown` when either side is unavailable — so "how old is this page" is
  answerable at a glance. `cairn wiki export --dir DIR [--force]` writes
  every promoted page as `DIR/{repo}/{page_id}.md` with its OKF frontmatter
  preserved (a non-empty target directory is refused without `--force`) and
  reports the exported count, and `cairn wiki enrich [<page-id>|--all]`
  queues `wiki-page-enrich` tasks whose facts carry the page's current body
  plus fresh seeds; a critic-passing completion appends the new sections to
  the promoted body — the prior text stays in the page — and merges the new
  `## Sources` entries into the frontmatter (old entries first, deduped),
  riding the existing critic gate and bounded revise cycle. Enrichment
  requires an already-promoted page.
- Queue maintenance without store surgery: `cairn task drop <id>` marks a
  pending or in-progress task dropped — a terminal state no claim can touch
  (done tasks are refused; dropping an in-progress task releases its claim
  marker so the resource can be re-queued) — and `cairn task list
  --kind-prefix PREFIX` filters whole task families, e.g.
  `--kind-prefix wiki-page` lists every hop of the wiki chains. `cairn wiki
  status` derives the new `dropped` per-page state from the live chain, and
  retry's failed-only selection never resurrects a dropped page.
- Wiki rendering and onboarding: the dashboard's escape-first markdown
  renderer now renders inline code spans as `<code>` elements and GFM pipe
  tables as tables (still no inline HTML passthrough), so pages can use the
  two constructs technical writers lean on; and the generated agent docs
  (`cairn install-agents`) gain a `## Wiki` section walking the
  generate → claim → complete → `ask_compass` consumption loop, making the
  consumer side of the wiki visible to new workspaces.

### Changed
- Test suite reduced by ~470 cases with the core regression net intact, in
  three reviewable parts: the closed retrieval-quality campaign machinery
  retired lockstep with its CLI flags (see Removed); bench/dataset/soak
  infrastructure tests moved to an explicit `infra` marker tier that per-PR
  CI legs skip (`-m "not infra"`) but every main push runs, so the tier
  cannot rot; and subsumed pins pruned from the two largest audit-era
  files (`test_install_uninstall_fidelity.py` 74 → 32,
  `test_embedding_backend_quality.py` 70 → 35) plus duplicate suites
  (`test_t2_snapshot.py`, `test_chunk_spike.py`, the doctor-mirrored
  report tests, and the spike-era `test_big_tech_improvements.py` tests
  subsumed by their dedicated files) — every deletion justified by the
  surviving test that subsumes it. A new suite-hygiene tripwire pins the
  tier's shape (whole-file/class marks only, never per-test; no global
  pytest addopts, which would silently deselect the bench job's `-k t2`
  gate).
- Wiki generation quality: the planner excludes test-majority modules — a
  strict majority of the module's indexed files under
  `test`/`tests`/`spec`/`specs` path segments — from page plans entirely
  instead of letting them outrank product code by degree (a mixed module
  keeps its page; only modules whose test files outnumber code files are
  dropped). The critic reports each unresolved path once per completion
  regardless of how many citation forms mention it (the same dead path
  cited in the body and the footer no longer double-reports), and the wiki
  output spec — the `## Sources` footer requirement — now serves any task
  kind whose name starts with `wiki-page`, so revise hops and enrichment
  chains of any depth keep their output instructions.
- Docs set synced with the wiki surface: `docs/cli-reference.md` gains
  `wiki export`/`enrich` rows, the `dropped` state and fresh/stale
  staleness on `wiki status`, and `task drop`/`--kind-prefix`;
  `docs/knowledge-and-memory.md` covers the commit-sha provenance, the
  staleness model, the test-majority exclusion, and the enrich append
  semantics; `docs/mcp-tools.md` extends the wiki workflow's
  consume-and-operate step.

### Removed
- The closed retrieval-quality campaign machinery, retired with its CLI
  surface: `cairn eval --sweep/--out/--kfold/--folds`, the seeded-split,
  k-fold, lever-sweep and paired-bootstrap engines in `src/cairn/eval.py`
  (~1,500 lines), the one-shot runner/analyze scripts under
  `benchmarks/quality/{fr003-calibration,fr004-prf,fr005-mv,ladder-v2}/`,
  and their test suites. The campaign closed documented-shortfall-no-ship
  (no retrieval lever shipped), so no behavior changes; `cairn eval`
  itself (yaml fixture + graded ground truth) is unchanged, and the
  committed artifacts under `benchmarks/quality/` remain the record of
  the closed verdict (scripts recoverable from git history).

### Fixed
- A minimal install (pip/pipx from PyPI, no extras) crashed `cairn
  dashboard` on `ImportError: jinja2 must be installed to use
  Jinja2Templates`: starlette ships jinja2 only in its `[full]` extra, so
  the copy mcp pulls never brings it, and every dev/CI environment
  happened to install it via extras — masking the gap. jinja2 is now a
  declared runtime dependency (verified end-to-end in a base-deps-only
  venv), pinned by a test so it cannot be pruned as "unused" again.
- `cairn compass gaps` reported every module as uncovered: `detect_gaps`
  compared repo-qualified module ids against repo-relative compass
  `resource` fields, so the match could never succeed. Coverage now
  compares same-repo (or untagged) compass resources against the module's
  repo-relative path, keeping the segment-boundary prefix rule.

## [0.16.2] - 2026-08-31

### Added
- Live Mermaid rendering in the dashboard wiki detail view: mermaid fences
  now render as diagrams client-side (mermaid.js from CDN, strict security
  level), degrading to the visible code block when offline or JavaScript
  is unavailable. No new Python dependency — the renderer still emits
  escaped `pre.mermaid` blocks.

## [0.16.1] - 2026-08-31

### Added
- Agent-decoupled wiki generation: `cairn wiki generate --llm` plans a
  deterministic page outline from the code graph (overview + top modules by
  cross-module incoming degree, `--pages` cap) and queues one `wiki-page`
  task per page for any agent to claim and complete; completions are
  critic-gated (the `## Sources` footer is the wiki quality signal) and
  promoted as `Wiki-Article` concepts with verified `sources` frontmatter,
  while failing attempts run the existing bounded revise cycle. A
  `.knowledge/_wiki/manifest.json` manifest makes regeneration incremental
  (unchanged, promoted pages are skipped; `--force` re-queues everything)
  and powers `cairn wiki status` and `cairn wiki retry`;
  `--refine-catalog` queues a `wiki-catalog` refinement task whose
  validated outline drives the page tasks. The new `wiki_generate` MCP
  tool brings the server to 28 tools, and the dashboard gains a wiki tab
  listing pages with state badges and rendering promoted pages with their
  sources.
- Dashboard graph UX and landing coverage: the graph side panel's
  callers/callees/impact/affected-test rows are deep links into the
  symbol-focused graph (the store rides the href), and the FR-013
  degradation banner links one click into the Embeddings status view
  carrying the matching rung detail. The landing launcher grid now
  covers every sidebar view, including the Embeddings and Settings
  sections added in 0.16.0.
- Graph tab curation and side panel (dashboard): the module scope's default
  view now ranks candidates by degree (fan-in + fan-out) instead of an
  arbitrary first-50 rowid sample — which had been filling the canvas with
  test nodes — and excludes tests by default behind an explicit
  "Include tests" toggle, with `tests_included`/`truncated` reported in the
  scope metadata. A new `/graph/inspect` endpoint answers the panel's
  question for one symbol in a single call — identity (kind, file:line,
  docstring, same-name count), resolved callers and callees (capped, with
  honest truncation flags), and the depth-3 impact view with the
  affected-test classification reused from the impact layer. Selecting a
  node on the canvas fills the side panel; deselecting collapses it and the
  canvas keeps the full width.
- Environment propagation and wiring verification for custom `CAIRN_HOME`
  installs (root cause of #70): every cairn-generated integration now
  carries the store location — stdio MCP registrations embed
  `env.CAIRN_HOME` across all nine client shapes (the Claude global-scope
  registration uses the verified `claude mcp add -e` form), generated hook
  commands and the git post-commit template embed the assignment, and the
  LaunchAgent plist propagates it to the daemon. Default-home installs
  generate byte-identical configs. `cairn config --json` is a new
  read-only resolution probe (`cairn_home`/`workspace`/`db`/`knowledge`);
  `cairn install-agents` spawn-verifies every written stdio registration
  and reports per-client PASS/FAIL naming both stores on mismatch; and
  `cairn doctor` gains a tenth `environment` check auditing store
  existence, client-registration consistency (mixed severity: FAIL on a
  provable wrong-store or unreachable SSE endpoint, WARN on stale
  missing-env registrations), platform/transport supportability, and
  binary coherence. A missing store directory now fails with the resolved
  path, the env resolution chain, and the remediation on both the server
  boot and CLI paths, and a changed-`CAIRN_HOME` reinstall refreshes
  stale env in the zcode/opencode/kilo config shapes.

### Changed
- CI type-check gate hardened: mypy was driven from 63 reported errors
  (advisory `continue-on-error` step) to a clean run across all 172
  source files and is now a hard gate that blocks CI on new type
  regressions, matching the ruff gate's philosophy. The fixes were
  annotations and narrowing for our own code; targeted `type:
  ignore[...]` markers with justifications only where stubs are
  genuinely absent (protobuf codegen, OTel SDK re-exports,
  pydantic-settings version skew, the <3.10 entry-points dict shape).
- The 7 Medium-severity bandit advisory findings (6x B310 urlopen,
  1x B615 HuggingFace `from_pretrained`) are pinned with inline
  `# nosec` markers carrying their review rationale, so the advisory
  report stays empty while future genuinely-untrusted URL opens would
  still be flagged (no global skip list added).

### Fixed
- Eval harness latent crash in the lexical fallback: `search_symbols`
  returns `sqlite3.Row` rows, which have no `.get` — the fallback path
  (taken when semantic search raises, e.g. embeddings unavailable)
  crashed with `AttributeError` instead of degrading. Rows are now
  indexed directly (`r["name"]`, guaranteed by the SELECT).
- C# parser no longer emits an edge with a `None` target when a
  `new T<...>()` generic-name extraction finds no leading identifier;
  the edge is skipped instead.
- Storing a memory concept whose title is missing no longer feeds
  `None` into the slugifier (tier-id paths in both the file-backed and
  protocol stores now coerce an empty title first).

## [0.16.0] - 2026-08-28

### Added
- Embedding server backends — embeddings via any OpenAI-compatible
  `/v1/embeddings` server with zero torch footprint in the cairn process.
  `CAIRN_EMBED_BACKEND` gains `server` (explicit `CAIRN_EMBED_BASE_URL`),
  `omlx` (preset `http://127.0.0.1:8000/v1`), and `ollama` (preset
  `http://127.0.0.1:11434/v1`); oMLX, Ollama, LM Studio, llama.cpp, and
  vLLM all speak the same shape. The stdlib-urllib client chunks requests
  (`CAIRN_EMBED_SERVER_BATCH`, default 32), retries transient errors
  three times with jittered backoff, fails other 4xx loudly with the
  server's own message, and stamps rows `server/{netloc}/{model}` so the
  existing staleness/vec0 machinery works unmodified (measured bge-m3
  parity vs sentence-transformers: cosine 1.000000). Availability is a
  cached `GET /v1/models` probe that must list the configured model id;
  a server backend never silently degrades to hash vectors. Warmup fires
  one tiny probe at boot so the server-side lazy model load is off the
  first query. `local`, `hash`, and `openai` are byte-for-byte unchanged.
- Verified migration between embedding producers —
  `CAIRN_EMBED_MODEL_STAMP` aliases a stored stamp and arms a parity
  gate before any write: up to 16 stored chunks are re-embedded through
  the new producer and the mean cosine must clear 0.98 (same weights
  measure ~1.000; different models land far below), else the pass
  hard-aborts quoting the measured value. Switching local bge-m3 to a
  server serving the same weights therefore costs zero re-embeds.
- Fallback ladder + loud degradation — when the configured backend or
  model disappears, retrieval degrades in verified steps instead of
  crashing or lying: a parity-verified same-server candidate may serve
  the dense leg for the session (alias mechanics, zero re-embed;
  `cairn embed --adopt-server-model` makes the binding permanent), then
  a parity-verified local model, then the existing BM25/RRF hybrid with
  `provenance="bm25"`. The hash backend is never a rung. Results whose
  dense leg actually fell carry `degraded="embedding-backend"` plus a
  remediation hint; every degradation fans out to one warn-once log
  line, one `embed_server_degraded` telemetry event (six-reason enum,
  host+model payload only), an MCP result footnote, a doctor entry, and
  a dashboard banner. This also fixes embed errors propagating uncaught
  out of `semantic_search` (previously a backend outage crashed the
  search).
- Persistent configuration — `~/.cairn/config.json` with precedence env
  > file > default and mtime-based re-read, so running processes pick up
  edits without restart; file-persisted aliases arm the parity gate
  identically to env. The dashboard gains a Settings section (its first
  POST routes — loopback-only, confirm-gated base-URL changes, a
  write-only API key, live parity check) and an Embeddings status view
  (effective backend, resolved stamp, per-corpus counts and freshness,
  probe health, active fallback rung, per-knob source markers). `cairn
  doctor` grows embed-server probe/model-listing/parity/latency checks
  and config-source echo; the embed/semantic CLIs print server-specific
  remediation instead of the torch-install hint, and `install_hint`
  names the no-torch path. Docs: new server-backend sections in
  configuration.md (env table, oMLX safetensors walkthrough, privacy
  note) and retrieval.md (stamps, alias gate, ladder, doctor rule).

### Fixed
- Blank dashboard graph canvas: the module scope's name-based edge join
  multiplied same-named symbols across repos into parallel edges (10 of
  the 11 rendered edges were one `__call__`→`append` pair), and parallel
  edges send vis-network's force layout into a never-converging
  simulation — zero pixels painted, in every browser. Edges are now
  deduplicated on `(source, target, kind)` at the query layer and again
  client-side on initial load, and degree-ranked candidates exclude
  minified bundles and vendored/build paths (`*.min.*`, `vendor/`,
  `dist/`, `node_modules/`; `metadata.vendored_excluded` reports the
  count — one committed `vis-network.min.js` alone carried 1,060 junk
  symbols). The scanner gains a matching non-overridable
  `minified_asset` skip so future builds never index such bundles;
  existing stores are covered at query time without a reindex.
- The topbar's live-refresh Pause control no longer renders (dead) on
  the eight views without a live region: the `display: flex` rule had
  been overriding the `hidden` attribute.
- Health, Embeddings, and Projects views render stored timestamps
  humanized (`2026-08-21 09:00:00 UTC`, not raw ISO) and an
  unreadable vec0 row count as "row count unavailable" instead of the
  literal Python `None`.
- A failed embedding backend no longer crashes `semantic_search`: the
  dense leg is guarded end to end (first pass, PRF second pass, ANN and
  brute-force legs) and hard failures flow into the ladder above.
- Embedding-knob validation: invalid `CAIRN_EMBED_SERVER_BATCH` (zero,
  negative, non-numeric) and `CAIRN_EMBED_TIMEOUT` (non-finite,
  non-positive) fail loudly instead of crashing mid-pass or silently
  producing an empty index; malformed embedding-server responses are
  rejected with a body excerpt.
- `set_config_values` fsyncs before the atomic replace; corrupt or
  non-object `config.json` degrades to defaults with a warning instead
  of silence; ladder probes and parity checks honor file-persisted API
  keys, timeouts, and local-model settings; the cardinality guard pins
  the degradation reason enum to a local literal so enum drift fails
  the guard.

## [0.15.0] - 2026-08-27

### Added
- `cairn knowledge ingest` — staged multi-source document ingestion: repo
  doc-tree scans (allowlist walk, skip-list with logged reasons), fed
  markdown, and fed pdf/docx conversion behind the new `cairn[ingest]`
  extra (pymupdf4llm + mammoth + markdownify, lazy imports — the base
  install degrades to a reasoned skip). One parse/classify/identity/stage
  path produces an OKF outbox plus a dry-run manifest (staged output is
  redacted like the store); `--ingest` approval writes each row
  in-process via `add_document`, embeds, and verifies (count vs manifest,
  `cairn validate`, smoke search, idempotent re-runs). `--include-drafts`
  re-admits the whole draft-status family (tagged `draft`), not only the
  literal `draft` status. `add_document` gained an optional `description`
  parameter — surfaced as `--description` on `cairn knowledge add`, whose
  `--resource` flag is unchanged; with neither flag the default behavior
  is unchanged. Per-workspace overrides: `cairn.json` grows an `ingest`
  key layering classification rules and skip-list entries over built-in
  defaults.
- `install-agents` now supports the **omp** CLI: detection and MCP wiring
  alongside the existing clients. omp gets the shared `mcpServers` shape
  in `.omp/mcp.json` (workspace) or `~/.omp/agent/mcp.json` (global),
  plus the two native omp subagent files `cairn-explorer.md` and
  `knowledge-steward.md` under `.omp/agents/` / `~/.omp/agent/agents/`;
  uninstall strips the MCP entry and both agent files per scope
  (workspace, global, or all).

### Changed
- Docs set rewritten from a fresh code survey, agent-first: new
  `docs/README.md` index, `architecture.md`, `indexing.md`, `retrieval.md`,
  `knowledge-and-memory.md`, `mcp-tools.md`, `cli-reference.md`, and
  `configuration.md`, plus four standalone diagrams under `docs/diagrams/`
  (system architecture, indexing, retrieval, doc ingestion). Every
  identifier is verbatim from source; no hand-cited line numbers.
  `README.md` / `AGENTS.md` / `CONTRIBUTING.md` pointers rewired to the new
  set.

### Removed
- Legacy doc set (15 files) and the entire `specs/` tree (102 files) —
  `docs/review-checklist.md` and `docs/release-checklist.md` are the only
  pre-existing docs kept.
- Benchmarks-doc machinery retired with its target:
  `docs/benchmarks.md`, `scripts/gen_benchmark_tables.py`,
  `tests/test_gen_benchmark_tables.py`, and the CI step that guarded the
  generated tables (T018). Benchmarks themselves still run via
  `cairn bench`; only the generated-doc publication path is gone.

## [0.14.4] - 2026-08-26

### Added
- `install-agents` now supports the **kilo** CLI (Kilo Code): MCP wired
  into `kilo.json` (workspace) or `~/.config/kilo/kilo.json` (global)
  under the `mcp` key — the opencode-format schema kilo documents
  (`type: remote` + `url` under the SSE default, `type: local` +
  command-array for `--stdio`). Detection covers the `kilo` CLI on PATH,
  `~/.config/kilo/`, and a workspace `kilo.json`/`.kilo/`; uninstall
  strips all scopes.

### Fixed
- The SSE-by-default transport now also covers the two subprocess MCP
  registrations: `install-agents --client claude --scope global` registers
  via `claude mcp add --transport sse --scope user cairn <url>` and a
  droid install with the `droid` CLI on PATH registers via
  `droid mcp add cairn <url> --type sse`. Both previously ignored the
  transport setting and always registered a stdio command spawn, so a
  global/default install silently ran one process per client while the
  CLI summary claimed SSE. `--stdio` still opts out; the shared daemon
  URL resolution is deduplicated in one `default_sse_url` helper.
- agy (Antigravity) SSE installs now write the documented remote shape —
  `mcpServers.cairn.serverUrl` — instead of the shared `type`/`url`
  fields. Antigravity does not support legacy `url`/`httpUrl` fields
  (per its docs), so the previous entry was silently ignored and cairn
  never connected. The stdio shape (`command`/`args`) is unchanged.

## [0.14.3] - 2026-08-26

### Changed
- `install-agents` now defaults to **SSE** transport for every supported
  client, instead of only when the SSE daemon happened to be reachable
  (falling back to stdio otherwise). Claude Desktop still always gets a
  stdio config — the app does not support SSE/HTTP MCP transports. If the
  daemon is not reachable at install time, the CLI prints a note to run
  `cairn serve start`; `--stdio` opts out globally.

### Fixed
- `install-agents --scope global` for ZCode now writes the MCP entry to
  `~/.zcode/cli/config.json` — the file the ZCode CLI actually reads for
  user-scope MCP servers (skills/commands/agents still go to `~/.zcode/`).
  It previously wrote `~/.zcode/config.json`, which the CLI does not read
  for MCP servers, so global installs silently never connected — sessions
  reported "Required MCP server is not connected: cairn". Re-running the
  installer migrates an existing legacy entry (strips it from the old
  path), and uninstall/installed-detection now know both paths.

## [0.14.2] - 2026-08-25

> **Focus:** two robustness fixes — `cairn embed --install-deps` no longer
> corrupts (and can now self-repair) when multiple Python interpreters share
> a machine, and `cairn upgrade` / the model downloads show one progress
> line instead of streaming pages of installer/downloader output.

### Fixed
- `cairn embed --install-deps` no longer breaks — and becomes unrepairable —
  when two Python interpreters share one machine. The semantic-dependency
  directory is now scoped per interpreter ABI (`~/.cairn/lib/cp311/`,
  `~/.cairn/lib/cp314/`, …): the stack ships ABI-specific wheels, so a single
  flat `~/.cairn/lib` silently corrupted when e.g. a 3.11 dev venv and a 3.14
  install both ran `--install-deps` into it. The mixed dir then failed every
  install verification (`ImportError: cannot import name '_regex'` …) and
  pip's `--target` skip-if-satisfied semantics meant re-running the install
  could never repair it — pip reported success while the broken cp311
  binaries stayed in place. Existing flat installs keep working without a
  reinstall (the legacy dir stays on `sys.path`, shadowed by the ABI dir),
  and an explicit `CAIRN_LIB` is honored verbatim. A failed post-install
  verification now wipes the lib dir and reinstalls once from scratch — the
  only sound repair for an interrupted or foreign-ABI install — and the
  no-pip uv fallback pins `--python` to the running interpreter so uv can no
  longer resolve wheels for a different ABI than the one running cairn.
- `cairn upgrade` no longer dumps the installer's raw output into the
  terminal (50+ lines of pipx/uv/pip venv-creation and
  Collecting/Downloading/already-satisfied noise from a single upgrade).
  The reinstall now runs behind the same single live progress line as
  `cairn embed --install-deps`; the installer's output is captured and
  shown only when the upgrade fails, followed by the exact manual retry
  command, and a failed upgrade now exits non-zero instead of silently
  returning 0.
- `cairn embed --download-model` and `cairn download-reranker` get the same
  treatment: the model fetch runs in a child interpreter behind one live
  progress line instead of constructing the model in-process, which let
  HuggingFace print one tqdm bar per repo file (plus transformers warnings)
  straight into the terminal for an ~836 MB / ~1.1 GB multi-file download.
  The child shares the parent's HuggingFace cache, so the weights are
  immediately available to every process; the downloader's captured output
  is shown only when the fetch fails.

## [0.14.1] - 2026-08-25

> **Focus:** one bugfix — `cairn embed --install-deps` (and
> `--download-model`) no longer sit dead-silent and look hung while the
> freshly installed semantic stack loads for the first time.

### Fixed
- `cairn embed --install-deps` no longer looks hung after the dependency
  download finishes. The post-install verification import now runs in a
  fresh subprocess under a live progress bar ("Verifying install …")
  instead of silently importing torch/sentence-transformers in-process —
  30s+ of dead-quiet terminal on a first install while macOS validates
  ~150 freshly installed native libraries, which users understandably read
  as a hang. The subprocess pays the same one-time cost, shows live
  progress, and warms the OS caches so the next `cairn embed` imports at
  full speed. `cairn embed --download-model` gets the same treatment: it
  now prints a "Loading the semantic backend …" line before its in-process
  availability import, which sat equally silent. The old in-process path
  also evicted numpy from `sys.modules`; numpy's C core cannot survive a
  second initialization in one process, so any later numpy import in that
  process would have failed.

## [0.14.0] - 2026-08-25

> **Focus:** a two-train release — Kotlin support moves to the
> actively-maintained fwcd tree-sitter grammar (vendored in-tree as a compiled
> extension, modern syntax parses clean, per-platform wheels), and the
> dashboard gets its GitNexus-inspired visual overhaul with live typeahead
> graph search.

### Added
- Modern Kotlin parses cleanly — files using recent Kotlin syntax (KEEP-0438
  destructuring in all four forms, `when` guard conditions, multi-dollar
  string interpolation, trailing commas in parameters/arguments/indexing/
  lambda and destructuring positions) now index without error nodes. A new
  scan test parses every fixture under `tests/fixtures/kotlin/modern/` and
  fails on any ERROR/MISSING node, so grammar regressions surface
  mechanically instead of silently degrading graph extraction.
- Dashboard visual overhaul — a sidebar app shell with GitNexus-inspired
  design tokens across every view: restyled tables, badges, cards, window
  controls, and chain pills; stat tiles, export chips, and segmented
  window controls; a landing launcher; a reworked graph view (kind colors,
  communities, label discipline, spiral layout, kind filters, counts
  legend, canvas controls). The graph's symbol search becomes a live
  typeahead: matching symbols appear in a dropdown while typing
  (prefix-match `/graph/suggest` endpoint, case-insensitive, shortest
  first, kind/file context), navigable by arrow keys, Enter, or click —
  the old type-blind confirm flow remains as the Enter fallback.

### Fixed
- Stale dashboard assets across upgrades — static responses now send
  `Cache-Control: no-cache` and asset URLs carry a mtime version, so a
  browser holding an old cached `app.js` never renders it against new
  HTML. The last selected workspace is remembered per browser
  (localStorage), so bare visits return to it instead of the launch
  store.

### Changed
- Kotlin grammar swapped to the vendored fwcd grammar — the dormant
  `tree-sitter-kotlin` PyPI dependency (last upstream change January 2025)
  is replaced by fwcd's actively-maintained grammar, vendored in-tree at a
  pinned commit (`vendor/tree-sitter-kotlin/`, NOTICE records the pin) and
  compiled into cairn's own wheels as the `cairn._tree_sitter_kotlin`
  abi3 extension. The dependency is removed outright — no fallback loader,
  a single Kotlin grammar path. Kotlin extraction (symbols, call edges,
  inheritance, imports, the `operator fun invoke` rewrite) is unchanged:
  the golden corpus stays byte-identical and the scip-java hybrid merge
  joins against the new parses unchanged. With the in-tree extension,
  `cairn-intel` wheels are now per-platform (cp310-abi3; macOS Apple
  Silicon, manylinux x86_64/aarch64, Windows) built by a pinned
  cibuildwheel matrix, with every wheel smoke-testing its own grammar at
  build time — `pip install cairn-intel` stays toolchain-free. Two
  platforms are deliberately not shipped: musllinux (sqlite-vec, a core
  dependency, publishes no musl wheels, so an Alpine install can never
  resolve) and Intel macOS (cryptography — pulled transitively via
  mcp's `pyjwt[crypto]` — has dropped Intel-macOS wheels; the first
  per-wheel install test is what surfaced both limits).
- The dashboard subsystem is now documented: `cairn dashboard` entry in
  the CLI reference, a Local dashboard section in the architecture guide
  (read-only and loopback-only invariants, store selection, estimate
  provenance), and README coverage.

## [0.13.0] - 2026-08-20

> **Focus:** the dashboard-v2 train — `cairn dashboard` grows from a
> read-only window into the graph into a complete operational console for
> months of recorded agent traffic: scale, liveness, navigation, machine-wide
> store switching, CLI-side usage recording, and an operational-polish pass.

### Added
- `cairn dashboard` — a local, read-only web dashboard (127.0.0.1:8765,
  zero new runtime deps): projects overview with index/embedding status,
  interactive project graph (vendored vis-network, scope/depth controls),
  tool-call history with filters, per-tool estimated token usage ranked by
  cost, session-grouped tool call chains split at inactivity gaps, plus
  health / memory / task-queue panels. A missing DB renders guidance
  ("run `cairn build`"), never an error page.
- MCP tool-call recording — `tool_metrics` gains `req_chars`, `resp_chars`,
  and a redacted `args_summary` (additive migration; buffered off the hot
  path, flushed on clean shutdown), and the server stamps a per-process
  `CAIRN_SESSION` id so history and chains group per session.
- Traffic views at months of scale — history/tokens/chains gain time
  windows (24h / 7d / 30d / all) and keyset pagination over a new
  `(invoked_at, id)` index, so a store with 10.5k+ recorded calls renders
  within its budget; chains are bounded with per-session expand.
- Live traffic views — poll-based auto-refresh on history/chains/tokens
  (a re-arming loop gated on tab visibility) with pause/resume, a
  disconnected banner, and filter/scroll preservation across refreshes;
  proven by a 30-cycle soak asserting row-set equality.
- Cross-view links — every entity drills down in one click: tokens→history
  and history→chains row links that carry the active window, a chains
  session filter, `/graph` linked from both navs, and node inspection via
  select (single click) with doubleClick reserved for expansion.
- Graph navigation — symbol search-to-focus with a disambiguation
  candidates endpoint, doubleClick node expansion via `/graph/neighbors`,
  and a force/hierarchical layout toggle that preserves the camera and
  persists in the URL.
- Workspaces launcher — `/workspaces` gives a machine-wide overview of
  every known store (registry ∪ directories, four-state enumeration,
  stat-first budgeted probes) and `?store=` switches every view to another
  workspace without a server restart, with full filter/link carry.
- CLI usage recording — `cli:*` command invocations are recorded beside
  MCP tool calls into `tool_metrics` with a `source` column (`mcp`/`cli`,
  additive migration, buffered like the MCP path): the history view
  displays and filters by source, the tokens view includes CLI usage under
  `cli:*` names, and terminal/tmux/CLI session ids never render as
  "unknown".
- Dashboard operational polish — warm health: probe results (reranker/ANN
  checks) prewarm on a background thread at server start and serve from a
  stale-while-revalidate cache, so the first `/health` never pays the
  sentence-transformers import; the health panel gains a Retention card
  showing the policy in force and current store size. Token estimates
  become mode-aware: an exact tokenizer (via the optional `[semantic]`
  extra, no new deps) calibrates the chars-per-token divisor per window
  from the store's summaries, with the active mode always labeled and
  `heuristic (chars/4)` as the zero-dependency fallback. Truncation
  observability: `tool_metrics` gains `truncated_from_chars`/
  `truncated_to_chars` recorded per truncated call (durable past the
  events-table cap), and the tokens view surfaces per-tool truncation
  counts (unknown rendered distinctly from zero). Usage retention:
  `tool_metrics` now ages out under `CAIRN_TOOL_METRICS_MAX_ROWS`
  (default 50000) and optional `CAIRN_TOOL_METRICS_MAX_AGE_SECONDS`,
  applied by the recording pipeline's flush transaction — never by the
  read-only dashboard. Export: `/history.csv|.json` and `/tokens.csv|.json`
  export the current filtered view (window/tool/session/source filters,
  RFC-4180-correct CSV). Dark theme: `[data-theme=dark]` palette with a
  pre-paint, localStorage-persisted toggle defaulting to
  `prefers-color-scheme`.

### Changed
- `cairn config --db` — prints only the resolved graph DB path (machine-readable,
  for scripting). The README self-demo already piped this into `sqlite3`; the
  flag now exists to match.
- Code-vs-docs drift fixes from a full docs audit. `docs/mcp-tools.md`: the
  freshness section now describes the live file watcher (`[watch]` extra, ~2s
  debounce, `pending_sync` staleness banners) instead of the pre-watcher
  boot-only model, and `semantic_search` documents its `rerank` parameter and
  the `CAIRN_RERANK_MIN_MARGIN` auto gate. `docs/cli-reference.md`: 15 (not 14)
  memory subcommands with `cairn memory embed` documented, `update
  --knowledge`, `config --db`, and the `build --staging`/`--repo` mutual
  exclusion. `docs/configuration.md`: `CAIRN_WORKERS` is clamped to [1, 256]
  (not uncapped); `CAIRN_LLM_BACKEND` documents `droid`/`opencode`/`claude`;
  `CAIRN_CHUNK_VARIANT` documents all seven variants; the `openai` embed
  backend's `OPENAI_API_KEY` requirement is stated; `CAIRN_CONN_POOL`,
  `CAIRN_WARM_MODELS`, and `CAIRN_RERANK_MIN_MARGIN` are documented.
  `docs/contribution-workflow.md`: counts all nine CI jobs (the test matrix
  expands to five per-version checks) and adds the DS-v2-seal and advisory
  Bench rows to the gate-failure decision table.
- Second strict docs re-audit: the MCP server exposes 27 tools across **4**
  layers, not 5 — corrected across every surface that carries the phrase
  (mcp-tools.md, architecture.md, architecture-overview.md, quickstart.md,
  cli-reference.md, README, AGENTS.md, the server.py docstring, the
  agent-install template `_common.py`, and the two surface-sync assertions in
  test_agent_surface.py). The 1/2/4/5 tool-layer numbering stays: it follows
  the router's L1–L5 taxonomy (L1 graph, L2 wiki, L3 compass, L4 memory, L5
  knowledge), where wiki (L2) + compass (L3) share one tool group — so there
  is no Layer 3 section (the router itself genuinely routes across 5 layers
  and is unchanged). `architecture-overview.md` states the transitive closure
  depth correctly: `transitive_edges` is materialised to distance 4
  (`CLOSURE_MAX_DEPTH`), serving depth ≤ 3 DFS queries — the doc said
  "depth 3". The `resolver.py` module docstring now lists the type-aware tier
  (Tier 0) it actually runs first.

## [0.12.1] - 2026-08-18

> **Focus:** documentation as a product surface — no behavior changes to the
> indexer, query path, or MCP tools. The README and the `docs/` set are
> restructured for human navigation, the completed spec campaigns are audited
> and archived, and the release ships one dev-tooling fix.

### Added
- `docs/README.md` — a docs index grouping the doc set by reader need (start
  here / how it works / evidence / operate / contribute); every `docs/` page
  now opens with a scannable orientation block (what/when summary + Contents
  table on long pages) and a back-link to the index.
- `benchmarks/README.md` — the artifact-by-artifact inventory: all 30
  committed measurement JSONs keyed by path, each named by its human-readable
  companion (one-command drift detector included).
- `scripts/check_doc_links.py` — relative-link checker over `docs/` +
  `README.md` + `benchmarks/README.md` with a resolution-based back-link
  advisory (exit 0/1).

### Changed
- README revamped after the codegraph presentation pattern: linked TOC,
  numbered Get Started (install → wire agents → build → stay fresh →
  uninstall), a Language Support table (14 languages, extensions, per-language
  SCIP/JSX/header-sniffing detail), Why cairn with honest trade-offs, an
  architecture diagram, and a Measured Results section fed by committed
  benchmark artifacts only.
- Completed specs (benchmark-datasource, retrieval-quality,
  retrieval-quality-v2) re-audited at `8dbf2ca` — every FR verified DONE with
  verify commands re-run green — and archived under `specs/archive/`;
  superseded `docs/phases/` sets removed.
- Test-suite comments trimmed to general-purpose (assert-narration, stale
  fossils, fixture-relocation history; 16 lines, zero behavior change).

### Fixed
- `scripts/ci-local.sh`: the bench job died at its install step
  (`pip install -e ".[]"` is not a valid requirement); extras-free installs
  now use plain `-e .`, matching CI's bench job.

## [0.12.0] - 2026-08-17

> **Focus:** the second retrieval-quality campaign — an evidence-base upgrade,
> not a default change. `cairn eval` gains k-fold cross-validation (>=5 seeded
> folds, pooled per-query paired bootstrap); DS-v2 brings a cross-corpus ground
> truth (198 queries over yarl + attrs-26.1.0, sealed by a new CI job); and
> three new levers are measured for the first time — IDF-aware enrichment,
> RM3 pseudo-relevance feedback, and multi-vector-per-symbol embeddings
> (`cairn embed --multivector`). Multivector reached both SC-1 targets on
> DS-v1 (recall@10 0.5588, MRR 0.3395 — the first configuration to do so) but
> was refuted zero-shot on DS-v2, so nothing ships; the honest verdict lives
> in the unified ablation record, and four scope-audit defect fixes (seal
> re-mint, k-fold embedding-state isolation, the vecmv purge trap, mv row
> metadata) round out the release.

### Added
- **Retrieval-quality evidence base, second campaign (no default changes)**:
  k-fold cross-validation in `cairn eval` (`--kfold`, >=5 seeded folds, pooled
  per-query paired bootstrap — per-fold spread descriptive only); a DS-v2
  cross-corpus ground truth (198 queries over yarl + attrs-26.1.0, per-corpus
  rows + macro-average); IDF-aware query enrichment (`enrich_idf`, cutoff 0.90
  via the persisted `term_df` table); RM3-style pseudo-relevance feedback
  (`prf` + `prf_docs`/`prf_terms`/`prf_lambda`, replaces-not-stacks rerank);
  and multi-vector-per-symbol embeddings (`cairn embed --multivector`,
  `multivector` query flag; name/docstring vectors, max-score dedup,
  vecmv_ ANN index). All levers flag-off by default. The confirmation ladder
  cleared three candidates on the DS-v1 k-fold guard — multivector reached
  both SC-1 targets there (0.5588/0.3395) — but zero-shot DS-v2 refuted
  transfer for all of them, so nothing ships and the shortfall + next
  binding constraint (lever generalization) are documented in
  `benchmarks/quality/ablation.md`.

### Changed
- **CI bench: rolling same-class baseline**: the advisory comparison now
  targets a rolling baseline minted on every `main` push (same hosted
  runner class) instead of the reference-local committed artifact, with a
  SHA sidecar naming the commit it was minted on (the attribution fix for
  the old rolling design); the committed DS-v1 artifact stays as the
  cold-start fallback, the CLI's machine-profile check now buckets
  same-pool `runner_class`/`os` stamps at class level (CI-vs-CI renders
  clean; cross-class pairs still warn), and the advisory PR comment names
  which baseline the numbers are against.
- **Unified ablation record**: the two retrieval-quality campaign records
  (`ablation.{json,md}` v1 + `ablation-v2.{json,md}` v2, artifacts of the two
  campaign PRs) merged into one `benchmarks/quality/ablation.{json,md}`
  (schema `cairn-quality-ablation/2`); the first campaign's `/1` record is
  embedded verbatim under `campaigns.retrieval-quality-v1` (original blob
  hashes recorded; git history keeps the standalone originals), and the two
  guard test files merged into one `tests/test_ablation_artifact.py`.
  Dataset labels (`DS-v1`/`DS-v2`) and measurement families are untouched —
  they name datasets and protocols, not campaign versions.
- **Docs synced with the retrieval stack**: architecture docs (html +
  overview + query-flow + diagrams) now cover the `embeddings_mv`/`vecmv_`
  dual index, the `term_df` table, and the flag-off PRF/multivector/IDF
  levers; `docs/benchmarks.md` documents the eval sweep/k-fold harness,
  DS-v2, and the campaign verdict; `docs/cli-reference.md` gains
  `--multivector`, `--sweep/--kfold/--folds`, and the bench baseline flags;
  README adds a `cairn eval` row. Also corrected pre-existing stale claims
  (27 MCP tools, 8 memory tools, 5 resolver tiers, incremental `cairn update`
  rebuilding derived indexes).

### Fixed
- **Scope-audit defects from the retrieval-quality-v2 campaign** (audit
  2026-08-17; none affect the campaign's conclusions — its sweeps used no
  variant combos and no ship happened): `tree_hash` now excludes build-noise
  directories (`__pycache__`, `.ruff_cache`, `.mypy_cache`, `.pytest_cache`)
  — hash-neutral for clean trees — and the DS-v2 attrs corpus seal is
  re-minted over the committed content (the old pin was minted over an
  authoring tree with untracked noise, so a fresh clone failed the seal);
  the seal now also runs as a CI job (`Verify DS-v2 seal`). `run_sweep` /
  `run_sweep_kfold` measure every combo under its own declared embedding
  state (a state machine snapshots the session baseline and restores it
  before any non-variant combo that follows a variant one — previously
  folds >= 1 and later combos inherited the last variant's embeddings).
  `purge_stale_models` no longer drops the active `vecmv_<model>` index
  (`LIKE 'vec_%'` matched `vecmv_` too because `_` is a SQL wildcard; both
  index families are now kept/dropped by exact model membership). The DS-v2
  zero-shot runner derives the `mv` row marker from the combo definition
  instead of hardcoding `false`, and the committed `ablation.json` /
  `rows-ds2.json` multivector rows are corrected to `mv: true` (the DS-v1
  record is embedded verbatim and untouched).

## [0.11.0] - 2026-08-16

> **Focus:** performance across the whole arc an agent feels — query path,
> write path, freshness, and evidence. Impact queries answer from the
> precomputed closure (20.9 ms → 0.1 ms p50); the server pools connections
> (11.7×) and pre-warms its models (first semantic query 9.4 s → 0.3 s);
> rerank is confidence-gated behind a calibrated threshold; `cairn update`
> maintains derived indexes incrementally (single-file update at 1,000 files:
> 377 s → 9.7 s, 2.5% of a build); the ANN index stays in sync per
> upsert/delete with drift surfaced in doctor and status; with the `[watch]`
> extra, `cairn serve` sees edits live (save → queryable in ~2 s); and a new
> agent-effort benchmark publishes the harness cost story (99% fewer tool
> calls, 99.5% fewer tokens vs a grep/read control). numpy became a core
> dependency to keep the fallback scan fast. Full methodology and tables in
> `docs/benchmarks.md`; phase record in `docs/phases/performance-gap/`.

### Added
- **Retrieval-quality tuning infrastructure**: an ablation harness with held-out
  discipline (seeded 50/50 split; selection-stage evaluation of validation ids fails
  loudly; paired-bootstrap accept guard with t cross-check) — `cairn eval --sweep`;
  explicit `RetrievalParams` injection (threshold, RRF k/weights, pool sizes, rerank,
  sparse top-N, enrichment flag) threaded through `semantic_search` with
  None-means-today's-default equivalence; deterministic query enrichment (identifier
  extraction + an OR-terms FTS path fixing the empty-BM25 defect for sentence queries —
  wired, default off on measurement); field-dropout chunk variants with a recipe param;
  structured rerank pairs with pinned 512-token query-priority truncation (default
  reverted to flat on measurement: -10.4pp MRR); warm-time measurement harness +
  artifact (cold 15.5s → warm 232.6ms, 66.6×); DS-v1.1 quality mint with retrieval-state
  stamping; and the committed ablation record (`benchmarks/quality/ablation.{json,md}`,
  22 rows). The SC-1 improvement targets were NOT reached (shipped config unchanged at
  L1 recall@10 0.4174 / MRR 0.2862): five bootstrap-guarded candidates all failed
  significance on the 58-query ground truth (best Δ+0.112 at p=0.118) — the shortfall is
  documented with full evidence, and the ground-truth size is identified as the binding
  constraint (DS-v2 is the unlock).
- **Benchmark datasource (DS-v1)**: a pinned, versioned comparison substrate —
  T1 synthetic corpus content-pinned by manifest hash in CI; T2 vendored yarl
  snapshot (437 KB, Apache-2.0, full provenance) with a hand-verified ground
  truth (82 queries / 234 expectations, 100% verified against a real build);
  committed `benchmarks/baselines/DS-v1/` artifacts stamped with dataset
  version, cairn version, and machine profile; `cairn bench --baseline DS-v1`
  with an advisory profile-mismatch warning; docs/benchmarks.md reference
  tables generated from the baselines between sentinels (hand-edit-guarded in
  CI); T3 scale pins (home-assistant/core, torvalds/linux) with a local
  fetch-by-pin command that verifies HEAD == pin exactly. First real quality
  baseline: L1 recall@10 = 0.4174, MRR = 0.2862.
- **Live file watching**: with the `[watch]` extra installed, `cairn serve`
  now sees source edits made while it runs — debounced (≤2 s) file events
  insert `pending_sync` rows (so concurrent readers get staleness banners)
  and trigger an incremental update under the build lock, with contention
  absorbed and retried on the next batch. `CAIRN_WATCH=0` disables;
  read-only servers never watch. Live smoke: save → new symbol queryable in
  2.1 s.
- **Agent-effort benchmark** (`cairn bench --suite agent`): six task-shaped
  questions answered by scripted cairn tool sequences vs a deterministic
  grep/read control — measured 99.0% fewer tool calls and 99.5% fewer
  context tokens per query (grep wins concept-search wall-time; reported),
  with `--save`/`--compare` baselines and methodology in
  `docs/benchmarks.md`.
- `impact_analysis` index mode: precise, structural, depth ≤ 3 queries are
  answered from the `transitive_edges` closure in one indexed statement
  (~200× faster p50 on the bench corpus; shortest-path depths, DFS fallback
  for fuzzy/service/deep queries, non-exact names, unmaterialised closures,
  and seed cycles so cycle reporting is preserved). `use_index=False` pins
  the classic DFS; the closure is now seeded only with structural edge kinds
  and gains a `target_id` index.
- Golden parity harness (`tests/test_traversal_parity.py`) pinning
  `impact_analysis`/`trace_flow`/`get_dataflow` outputs on a resolved-edge
  corpus, plus index-mode invariant and DFS query-count tests.

### Changed
- **Dependencies**: `numpy>=1.24` is now a core dependency (was
  `[semantic]`-only) — it drives the batched cosine scan at ~0.7 µs/row vs
  ~28–39 µs/row for the (also improved) pure-Python fallback, and that scan is
  what `semantic_search` runs whenever no vec0 index exists. pip-audit clean at
  the locked versions.
- **Performance**: `impact_analysis`/`trace_flow` memoise per-name
  caller/callee/definition lookups (one query per distinct name per call
  instead of one per visited symbol); the MCP server pools read connections
  per (thread, db path) with atomic-swap detection and a `CAIRN_CONN_POOL=0`
  kill switch (connection+query path 0.826 → 0.071 ms, 11.7×). The perf
  suite now builds the transitive closure (matching real deployments) and
  adds an `impact_analysis_wide` fan-in benchmark.
- **Performance (semantic hot path)**: the server pre-warms the embedding
  and reranker models in a boot-time background thread when their weights
  are already cached (`CAIRN_WARM_MODELS=0` disables) — first
  `semantic_search` drops from ~9.4 s to ~0.3 s; the optional rerank stage
  is skipped when the fused ranking is already decisive
  (`CAIRN_RERANK_MIN_MARGIN`, default 0.45, plus exact-name corroboration;
  per-call `rerank` override on the tool), with a `rerank_skipped`
  telemetry event; the brute-force cosine fallback is a single batched
  matrix product instead of a per-row loop (2.8–6.4× on the scan).
- **Performance (write path)**: `cairn update` now maintains the derived
  indexes incrementally (affected-source closure re-derivation + per-name
  dataflow refresh) instead of rebuilding them from scratch — a single-file
  update on a 1000-file corpus drops from ~377 s (95% of a full build) to
  ~9.5 s (2.5%), verified row-for-row against full rebuilds by a 50-sequence
  property test. Embedding upserts keep the sqlite-vec ANN index in sync
  transactionally (delete+re-insert — vec0 has no replace idiom), deletion
  paths sync too, and `cairn doctor` reports direction-aware ANN drift
  (unindexed vs stale entries) with the recovery command.

### Fixed
- `semantic_search` no longer silently degrades to the FTS fallback when
  called with a bare `sqlite3` connection (no `Row` factory): retrieval rows
  are normalized at the fetch boundary, and a regression test pins it.

### Removed
- _Nothing yet._

## [0.10.0] - 2026-08-14

> **Focus:** observability & telemetry — the full spec (T01–T20): local-only
> event pipeline, build history, `cairn doctor`, metrics trends, optional
> OTLP export, and workflow wiring; plus a full 9-scope audit (4 P1 / 27 P2
> findings, all fixed same day) and a post-review remediation pass (report
> path redaction, telemetry retention across rebuilds, OTLP failure
> semantics, flush serialization, transcript redaction).

### Added
- **Observability (P0 quick wins, T01–T05).** Central logging config and
  visibility for previously silent degradations. `cairn.utils.logging.configure_logging()`
  is the single config point for the `cairn` namespace logger, wired into both
  the CLI group callback and the MCP server `run()`. It reads
  `CAIRN_LOG_LEVEL` (default `WARNING`; `DEBUG`/`INFO`/`WARNING`/`ERROR`/`CRITICAL`,
  case-insensitive; an invalid value falls back to `WARNING` with one stderr
  notice) and forces `DEBUG` when the `-v`/`--verbose` flag is set. The handler
  is **stderr-only** and never touches the root logger, so stdio stdout stays
  pure JSON-RPC and `caplog` still works in tests. The ANN brute-force fallback
  (when `sqlite-vec` is unavailable) now emits a one-time `WARNING` via
  `warn_ann_fallback_once`; an explicit `CAIRN_ANN_BACKEND=off` stays silent as
  an informed choice rather than a degradation. `cairn status` surfaces
  `parse_errors` (total count plus the newest five, silent when the table is
  empty) so a partially-failed build is no longer invisible. The previously-
  untested metric instrument/flush path is now covered by `tests/test_metrics.py`
  (decorator success/error paths, `_truncate_result` at `CAIRN_MAX_RESULT_CHARS`,
  and `_flush_metrics` drain/retry/read-only-skip).
- **Observability (P1 telemetry pipeline, T07–T11, T15).** A local-only event
  sink (`src/cairn/telemetry/`) generalizes the proven `metric_buffering`
  buffered-writer pattern: a deque + daemon flush (every 30s) + `atexit` +
  backlog cap, with one shared flush thread per process. Every previously-silent
  degradation path now emits at least one durable, low-cardinality signal into
  two additive SQLite tables — `events` and `build_runs` (`CREATE TABLE IF NOT
  EXISTS`; old DBs upgrade on connect, no migration entry needed). The event
  catalog: `ann_fallback`/`hash_fallback` (closes the silent ANN/hash backend
  gaps), `lock_contention` (emitted alongside the P0 one-time warning so the
  v0.9.x lock-wait class is now aggregatable, not just logged), `truncate_result`,
  `empty_result`, `semantic_backend` (backend/fusion/rerank/ms/n-results — so
  retrieval provenance stops evaporating), `task_lifecycle`, and `stray_swept`.
  `build_runs` persists one row per build/sync/embed/incremental pass (repos,
  files, symbols, edges, the exact/ambiguous/unresolved resolution mix, parse
  errors, skipped, phase timings), so resolver precision and build cost become a
  queryable trend rather than a forgotten summary dict. Attributes are enums,
  short fixed tags, or bucketed values only — never paths or free text — and a
  parametrized cardinality-guard test asserts every emitter's attr values stay
  in their declared enum sets (`tests/test_telemetry.py`). The new
  `CAIRN_TELEMETRY` env var (default `on`) is the master kill switch: `off`
  makes `emit`/`warn_once`/`note_contention` near-zero-cost no-ops. Turning it
  off stops **recording** but does not silence the one-time operational WARNING
  logs (lock-contention, ANN fallback, hash fallback) — those are operational
  signals, not telemetry data.
- **Observability (P1 health surfaces, T12–T14).** Three ways to consume the
  new data, all read-only and preserving the 27-tool MCP contract (no new tool):
  `cairn doctor` runs 8 health checks (schema integrity, embeddings backend,
  ANN, freshness, parse errors, lock contention, per-tool error/latency health,
  config echo), each PASS/WARN/FAIL, exiting 0 unless any check FAILs — so an
  agent or CI step can gate on it, and the previously-invisible `parse_errors`
  table is finally read by a command. `cairn metrics` gains `--builds` (build-run
  trend with the resolution mix), `--quality` (empty-result/truncation rate +
  backend mix), and `--contention` (lock events by site); the flagless output is
  unchanged. The `cairn://status` MCP resource appends a `health` block (active
  backend degradations, pending-sync count, last-build age, 24h tool error rate)
  so a single resource read answers "is this store degraded?".
- **Observability (P2 workflow integration + optional export, T17/T19/T20).**
  The telemetry surfaces are now part of the agent's own procedure (not just a
  passive dashboard): root `AGENTS.md` (+ the 4 synced guidance surfaces) add an
  after-task `cairn doctor` step whose FAILs feed `record_memory(type="mistake")`,
  and the PR/review/audit checklists gain a "does this change alter a
  fallback/performance path?" gate plus a Tier-1 "silent degradation" audit
  scope. `cairn report` prints a redacted diagnostic bundle (versions, the 8
  doctor checks, recent error events, config echo) for bug reports — every
  string field passes through `memory.privacy.strip_private_data`; never
  auto-uploads (`--json`, `--out`). Optional OTLP export: setting
  `CAIRN_OTEL_ENDPOINT` and installing the new `[otlp]` extra forwards cairn's
  local telemetry events as OpenTelemetry LogRecords — strictly lazy (zero
  module-level SDK imports; the default install stays OTel-free), best-effort
  (never blocks the flush), and fully off by default.

- **`cairn doctor` surfaces interrupted repo rebuilds.** The single-repo
  crash-recovery marker (`repo_build_state`, previously written and cleared
  but read by nothing) now feeds doctor's `freshness` check: a stale
  `building` row WARNs with a "re-run `cairn build --repo <repo>`" hint, so
  a repo left partial by a crashed rebuild is finally observable. The marker
  is also cleared only after the SCIP post-resolve import hook, so a crash
  during SCIP import stays detectable too.
- **`make ci-local` — clean-room CI replication via Apple's `container`.**
  `scripts/ci-local.sh` mirrors `.github/workflows/ci.yml` job-by-job
  (`test`, `test-all` for the 3.10–3.14 matrix, `security`, `typecheck`,
  `precommit`, `build`, `bench`) inside a bare Linux container driven by the
  Virtualization-framework `container` CLI — no Docker required. Host
  PATH/HOME/agent CLIs never leak in, so non-hermetic tests fail locally
  instead of on the runner. Venv/pip/pre-commit caches persist under
  `.cache/ci-local/`; `CI_LOCAL_ARCH=linux/amd64` runs the x86-64 image via
  Rosetta for GitHub-runner parity. (The old `make ci-local` target required
  Docker and ran only the pytest suite.)

### Changed
- **`mcp_server/metric_buffering` now writes through the shared telemetry sink.**
  `tool_metrics` recording is refactored onto `src/cairn/telemetry/` (one flush
  thread per process instead of two); the `tool_metrics` table shape and the
  flagless `cairn metrics` output are byte-for-byte unchanged, and the P0
  `tests/test_metrics.py` suite passes unmodified.

- **`cairn doctor` / `cairn report` no longer create a missing store.** Both
  are read-only diagnostics, but they opened the DB with `get_db`, which
  materializes missing files — so a typo'd `--db` produced an empty
  all-PASS "fresh install" (and a false-green exit code for gating agents)
  instead of an error. Both now stat the path first and degrade to their
  existing `schema` FAIL path with a "store not found" detail.
- **`cairn report` redacts absolute filesystem paths.** The privacy gate now
  collapses absolute local paths (POSIX, `~/…`, Windows) in every string
  field to `[PATH]/<basename>`, after the existing secret scrub — error
  text routinely embeds such paths via `str(exc)`, and the bundle is meant
  to be pasted into public issues. Workspace-relative paths and URL path
  portions survive.

### Fixed
- **Full 9-scope audit remediation (2026-08-14).** All 4 P1 and 25 P2 findings
  from the scope-audit pass, each ground-verified before fixing. Highlights:
  the atomic-swap no longer leaves the old WAL sidecar (silent build loss —
  found independently by two auditors); the build lock can no longer be
  defeated by its own error path (loser-unlink double-acquire); the knowledge
  layer redacts at the store chokepoint and session transcripts are stripped
  before queueing (4th incarnation of the codepath-divergence class, now
  closed at the store layer everywhere); `CAIRN_TELEMETRY=off` now provably
  stops ALL recording (build_runs + tool_metrics included);
  `semantic_backend` reports fusion/rerank execution truth with degraded
  flags; ANN no-index/stale-index states surface in doctor + the status
  health block; `cairn build --staging --repo` is rejected instead of
  destroying other repos; the stdio watchdog drains telemetry/metric/embed
  buffers before exit (was losing ≤30s of data per session end); the stray
  sweeper matches real editor spawn shapes, kills only lsof-verified
  db-holders, and re-verifies pids before SIGKILL; Ruby chained calls, PHP
  namespaced calls, and Kotlin class-body properties are recovered (dropped
  edges/symbols that golden fixtures had baked in); tool_metrics error
  messages are redacted at write time; store-chokepoint namespace guards
  protect CLI twins of guarded MCP ops; URI-embedded credentials are redacted.
  7 new BUGS.md entries record the classes; ~150 new tests across 6 commits.
- **Telemetry: fresh-DB init no longer emits a spurious lock-contention warning.**
  `note_contention("schema.migration")` was firing on every first-run `cairn build`,
  because the retained `transitive_edges.target_id` migration raises "duplicate
  column name" on a fresh DB (its `CREATE TABLE` already declares the column) and
  the contention call sat *before* the idempotent-duplicate check. That path is not
  lock contention — it now stays silent; only a genuine error (e.g. "database is
  locked") surfaces the warning. Regression guard:
  `tests/test_contention_visibility.py::test_fresh_db_init_emits_no_contention_warning`.

- **Telemetry history survives full rebuilds and staged builds.** The
  whole-file DB swap silently wiped `build_runs`/`events`/`tool_metrics` on
  every `cairn build`, resetting build trends, contention history, and
  doctor's freshness/tool-health windows. The analytics tables are now
  carried across the swap (fresh ids, time order preserved; `pending_sync`
  is deliberately dropped — a full rebuild recomputed that state).
- **OTLP export no longer silently loses data during a collector outage.**
  `BatchLogRecordProcessor` pops the batch before exporting and swallows
  exporter failures, so a dead endpoint popped every row as "exported".
  Export is now synchronous and failure-observing (a tracking wrapper
  around the OTLP/http exporter behind `SimpleLogRecordProcessor`): failed
  exports retain the rows for the next tick, an outage short-circuits the
  batch after one timeout (5s cap), and the OTLP side buffer is drained on
  normal MCP session end (previously up to 30s of export was lost per
  session).
- **Telemetry flush cycles are serialized.** The 30s daemon tick, the
  parent-death watchdog drain, `flush()` callers, and `atexit` can overlap;
  two concurrent flushes snapshotted the same rows, double-inserted them,
  and dropped never-written rows on the second pop. Both sinks (events,
  OTLP) now hold a flush mutex across snapshot → write → pop.
- **Session transcripts can no longer bypass redaction via the subprocess
  fallback.** With `CAIRN_LLM_BACKEND` set but the agent CLI unavailable,
  `SubprocessBackend.extract` fell back to `FileQueueBackend` carrying the
  raw transcript, persisting it unredacted into the task file — the exact
  codepath-divergence class the redaction audit claimed closed. `create_task`
  now applies the same `memory-*` privacy floor as `complete_task`.
- **`lock_contention` only means lock contention.** `note_contention` fired
  on any `OperationalError`, so FTS5-unavailable and missing-table failures
  (the reasons those `except` clauses exist) emitted phantom contention
  events that doctor's concurrency check and `metrics --contention` counted
  as real. Every swallow site now passes its caught exception and only
  genuinely lock-shaped errors ("database is locked/busy") emit the signal.
- **Telemetry event attrs enforce their policy at the coercion chokepoint.**
  Oversized strings nested in dicts/lists bypassed the truncation cap,
  `default=str` persisted `str(exc)` verbatim (routinely embedding secrets
  and absolute paths) into `events` — and, with OTLP on, onto the network —
  and no whole-blob bound existed. Attrs are now truncated recursively,
  stringified objects are scrubbed, and blobs over 4 KB drop to NULL (the
  event itself always survives).
- **CI flake: `test_to_file_writes_atomically`.** The test recomputed the
  expected content after the write while `to_markdown()` stamped
  `datetime.now()` at call time, racing the wall-clock second boundary
  (~1-in-1000 on any Python). The concept's timestamp is now pinned.

### Removed
- _Nothing yet._

> **Note (audit, post-T16):** an observability spec-conformance pass closed four
> gaps. `empty_result` now emits from the engine query layer named in the spec
> (`explore` and the `search_symbols` MCP-tool wrapper, in addition to
> `semantic_search`) and carries only `query_kind` (the non-spec `backend` attr
> was dropped; the per-backend view comes from correlating with
> `semantic_backend`); `cairn metrics --quality` scopes its empty-result rate to
> the semantic kind and adds an `empty by kind` breakdown. The `lock_contention`
> spec row was amended to match the implementation (`site: <module>.<function>`,
> no `wait_ms`). A `mypy` error in `doctor`'s freshness check was fixed
> (`bool(last_dt)` → `last_dt is not None`), and a stale cardinality-guard
> comment was corrected.

## [0.9.1] - 2026-08-13

> **Focus:** memory semantic recall + MCP lock-contention hardening (PR #23),
> plus a scope-audit pass that closed secret-redaction and dropped-edge gaps.

### Added
- **Memory + MCP server:** semantic recall pipeline and MCP server
  lock-contention hardening (#23). `recall_memory` now falls back to semantic
  similarity when lexical matching comes up empty; remaining MCP server
  lock-contention gaps are closed; orphaned memory embeddings are reaped at
  decay sites; lock behavior is covered by new tests.

### Changed
- **MCP server:** the background memory-embed flusher escalates to a `WARNING`
  log after repeated failures instead of retrying invisibly at `debug` level
  every 15s forever, so a chronically broken embed model is observable.
- **CI:** mypy is now advisory (step-level `continue-on-error`) so the ~60
  known type errors don't block PRs; new type regressions still print in the
  log for visibility.

### Fixed
- **Memory:** `evolve_memory` (the `memory_evolve` MCP tool / `cairn memory`
  evolve CLI) now redacts secrets from the new body before storage, matching
  `capture_memory`'s floor. A secret in an evolved body was previously
  persisted verbatim -- the same two-codepath divergence that once left
  `record_memory` unredacted.
- **Parsers:** constructor calls (`new Foo()`) in Java and PHP, and call edges
  inside class-field initializers in TypeScript and Java (`repo = createRepo()`),
  are now indexed as `calls` edges. They were previously dropped silently --
  the same edge-drop family as the `var-declarator` fix.
- **Agent install:** `cairn agents uninstall` now refuses to delete a directory
  that isn't cairn-scoped (named `cairn`). The `_rm_tree_if_cairn` helper
  promised this guard in its name but never enforced it; current callers were
  safe, but a broader path would have been wiped.

### Removed
- _Nothing yet._

## [0.9.0] - 2026-08-11

> **Focus:** backend language coverage — C#, C, and C++ parsers.

### Added
- **C# language support.** First-class tree-sitter indexing for C#: classes,
  interfaces, structs, records, enums with enum members, methods, constructors,
  properties, fields, call edges (invocation + `new` object creation), and
  `extends` / `implements` edges from base lists. Namespaces scope qualified
  names (`App.Models.User.Greet`). `using` directives captured as imports.
- **C language support.** First-class tree-sitter indexing for C: functions,
  structs (`typedef struct` → class symbol), call edges (including
  `p->method()` field-expression calls), and `#include` imports.
- **C++ language support.** First-class tree-sitter indexing for C++: classes
  with methods, namespaces (scope-qualified FQNs), inheritance edges
  (`base_class_clause`, with access-specifier skipping — `: public Engine`),
  template functions, field-expression calls (`obj->method()`) and
  template-function calls (`max_val<int>()`). A shared `_CFamilyParser`
  traversal drives both C and C++ (tree-sitter-cpp is a superset of
  tree-sitter-c), mirroring the TypeScript/JavaScript pattern.
- Parser modules now cover **14 languages**: Kotlin, Java, Python, Swift,
  TypeScript, JavaScript, Dart, Objective-C, Go, PHP, Ruby, C#, C, C++. The
  extension map gains `.cs/.csx`. C/C++ extensions (`.c/.cpp/.cc/.cxx/.hpp`)
  were already in the scanner; they now have parsers instead of silently
  failing with "No parser for c".

## [0.8.0] - 2026-08-11

> **Focus:** web-language coverage expansion — PHP and Ruby parsers, JSX
> component-reference tracking, and parser hardening from a deep audit.

### Added
- **PHP language support.** First-class tree-sitter indexing for PHP: classes,
  interfaces, traits, enums (PHP 8.1+) with enum cases, functions, methods,
  properties (including constructor property promotion), three call shapes
  (function / member / nullsafe `?->` / scoped `::`), `extends` / `implements`
  edges, and `require` / `include` / `use` imports (single, multi, and grouped
  `use Foo\{A, B};`). Uses the `php_only` grammar for clean declaration nodes.
- **Ruby language support.** First-class tree-sitter indexing for Ruby:
  modules, classes (including `class A::B` scope-resolution syntax), methods,
  singleton methods (`def self.foo`, `def obj.foo`), inheritance edges
  (including qualified superclasses `< ::Base`, `< User::Base`), call edges
  (zero-arg, parenless, safe-navigation `&.`, and block-bearing `each do ...
  end`), and `require` / `require_relative` / `load` imports.
- **JSX component-reference tracking.** The TypeScript / JavaScript parser now
  emits a `references` edge when it sees a capitalized JSX element
  (`<UserCard/>`), linking the enclosing component to the referenced
  component. This closes the largest blind spot in React / React Native
  codebases — previously JSX usage was invisible, so `cairn callers UserCard`
  missed roughly half of real inter-component relationships. Lowercase host
  tags (`<div>`, `<span>`) are skipped; member expressions (`<UI.Card/>`) and
  namespace names (`<foo:Bar/>`) resolve to the property / trailing name. The
  `references` kind resolves through the same tiers as `calls` and is surfaced
  by `get_callers` / `get_callees`, but is excluded from
  `STRUCTURAL_EDGE_KINDS` so `impact_analysis` / `trace_flow` treat a JSX ref
  as a usage, not a transitive call.
- Parser modules now cover **11 languages**: Kotlin, Java, Python, Swift,
  TypeScript, JavaScript, Dart, Objective-C, Go, PHP, Ruby. The extension map
  gains `.php/.phtml/.php3-5` and `.rb/.rbw`.

### Fixed
- **TypeScript / JavaScript variable-declarator initializer edges.** A
  pre-existing bug in `_handle_var_decl` dropped edges when a call,
  new-expression, or JSX element was the direct initializer of a variable
  declarator (`const x = getUser()`, `let r = new Foo()`,
  `const x = <UserCard/>`). The branch walked the value's children instead of
  visiting the value node itself, so the value's own type never dispatched
  through `_visit` and its edge was never emitted. Now fixed; verified no
  double-emission for nested calls. Predates the JSX work and affected calls
  too.
- **Ruby zero-argument and block-bearing calls.** The `argument_list` gate
  was based on a wrong assumption about the tree-sitter-ruby grammar: every
  `call` node is a real call (local-var reads are plain `identifier` nodes).
  `X.new`, `user.name`, `obj&.name`, `items.each do ... end`, and
  `users.map { }` now produce edges.
- **Ruby nested-class inheritance edges** no longer silently dropped. The
  `source_name` now uses the bare class name (matching the builder's same-file
  name lookup) instead of the qualified name.
- **PHP enums, nullsafe calls, and anonymous classes** now handled (previously
  dropped or polluting the enclosing scope). See the PHP parser module
  docstring for the full node-type reference.

## [0.7.1] - 2026-08-10

> **Focus:** a full-codebase audit remediation — 10 verified defects (P1–P10)
> and one architecture cleanup (A1), each with a regression test and a
> `docs/BUGS.md` entry. Plus a query-strategy decision tree for agents and a
> restructured, scannable bug registry.

### Added
- **Query decision-tree skill reference**
  (`agent_integration/skill/references/decision-tree.md`) — a top-down
  "what's your question → which tool" map with the full decision tree, the
  precise/fuzzy axis, and the pre-edit checklist. The `explore`-first
  workflow's escalation triggers (depth-2 blast radius → `impact_analysis`;
  unordered → `trace_flow`; pure L1 → `ask_compass`; token-based →
  `semantic_search`) are mirrored into all three agent-definition surfaces
  (SKILL.md, the AGENTS.md/CLAUDE.md generator, Cursor rules).

### Fixed
- **P1 — `record_memory` persisted secrets verbatim.** The hook auto-capture
  path redacted via `strip_private_data`; the primary MCP write path did not.
  Redaction now happens at the shared `capture_memory` chokepoint, so every
  caller (MCP, CLI, hook) gets it for free.
- **P2 — inverted parse-error telemetry.** `builder.py` counted the
  successful-parse payload slot (`r[5]`) instead of the error slot (`r[6]`),
  so a clean build reported ~100% errors. Off-by-one into the wrong tuple
  position.
- **P3 — `semantic_search` RRF fusion silently never ran.** The fusion path
  called `.get("id")` on a `sqlite3.Row` (no `.get()`), and the resulting
  `AttributeError` was swallowed by a bare `except Exception: pass` logged at
  `debug`. BM25 rows are now converted to `dict` at the boundary, and the
  degrade log moved to `warning` so a future regression is visible.
- **P4 — `_clear_repo` left `resolution='exact'` on orphaned edges.** After a
  single-repo rebuild, precise-mode queries (`get_callers`,
  `impact_analysis`) treated dangling, `target_id=NULL` edges as resolved.
  Now resets `resolution='unresolved'` in the same UPDATE, mirroring the
  incremental path.
- **P5 — failed SCIP import left partial writes uncommitted-but-persisted.**
  The builder caught the exception but never rolled back the shared
  connection; a later unrelated commit persisted the half-imported index.
  The except block now calls `conn.rollback()`.
- **P6 — schema "initialized" flag set before migration applied.** A
  mid-migration failure (disk full, locked file) permanently marked the path
  initialized, so every later `get_db()` skipped schema setup. The flag now
  sets after migration+commit succeed.
- **P7 — raw memory tier `concept_id` collision.** Raw captures used only
  `date + slug`, unlike every other tier which appends a uuid suffix. Two
  same-day captures with the same title overwrote each other. Now uses the
  same uuid-suffix scheme, keeping the date prefix for decay.
- **P8 — `knowledge_status` missing the scope guard `knowledge_delete` has.**
  `knowledge_status` could archive a compass/wiki/memory concept via a crafted
  `doc_id`. Now applies the same `knowledge/` namespace guard.
- **P9 — dead `depends_on` key in `knowledge_search`.** The cross-repo
  enrichment line read `deps.get("depends_on")`, but `cross_repo_deps`
  returns `dependencies` — so the documented "cross-repo bridge" line never
  printed, in both the MCP tool and the CLI. Fixed the key and value
  extraction (list of dicts, not strings) in both.
- **P10 — Swift modifier extraction polluted by attribute text.** The nested
  `modifiers`-node path appended any child text unconditionally; the
  direct-child path filtered through `SWIFT_MODIFIERS`. The tree-sitter Swift
  grammar nests `@available` attributes inside `modifiers`, so attribute text
  leaked into the modifier list. Both paths now filter through
  `SWIFT_MODIFIERS`, matching Java/Kotlin.
- **`IncompleteFieldDefinitionWarning` import hardened.** The 0.7.0 warning
  suppression imported the class unconditionally, but `pydantic_settings`
  2.14.x doesn't define it. The import is now defensive so the module loads
  on both old and new versions.

### Changed
- **A1 — removed dead `AppContext` lifespan scaffolding.** `AppContext` /
  `app_lifespan` were wired to thread config through requests, but no
  `@mcp.tool()` consumed the lifespan context — a half-finished refactor
  implying a contract that didn't hold. Removed the dataclass; kept
  `app_lifespan` as a minimal no-op (FastMCP requires it); documented
  `_conn()`/`_store()` as the single config source of truth. The
  more-correct fix (wire `ctx` through all 28 tools) is deferred to a
  separate spec.
- **`docs/BUGS.md` restructured** for scannability: an index table (date,
  slug, area, one-line symptom) as the navigation layer; a TL;DR line under
  each entry heading as a scan-anchor; entries stay chronological and
  append-only.

## [0.7.0] - 2026-08-10

> **Focus:** the verification contract becomes the product — a machine-checked
> promise that every `exact` edge is resolved, every doc symbol is
> graph-verified, and the LLM is never in the query path. Plus a memory moat
> (stale-flag + build hints) and a one-command rerank setup.

### Added
- **`cairn verify <doc-id>`** — run the deterministic critic on any single
  compass/wiki/memory concept and print the verdict (passed, errors, warnings,
  quality). Read-only; exit 1 on blocking errors, 2 on a missing doc, 0 on
  pass. The user-facing front to the critic gate that promise #2 rests on.
- **Structured critic verdict in MCP `generate_flow`** — `generate_flow` now
  appends a fenced `cairn-critic` JSON block (`passed` / `quality_score` /
  `errors` / `warnings`) after its prose, so agents can parse the verdict
  without regex. Additive: the existing response string is unchanged.
  `ask_compass`'s file-path-aware mode also surfaces the verdict when it loads
  a compass concept.
- **`cairn download-reranker`** — a dedicated command to pre-fetch the
  CrossEncoder reranker weights into the local HuggingFace cache, so the first
  reranked query isn't blocked on a download. `--model` overrides; default is
  `BAAI/bge-reranker-base`.
- **Memory-recall STALE flag.** `recall_memory` now derives a discrete `[STALE]`
  verdict from the `refs-verified` fraction it already computed: a memory is
  flagged when any cited backtick file/symbol no longer exists in the graph.
  Prose-only memories (no backtick refs) surface as `refs-verified=n/a (0 refs)`
  rather than a misleading `1.0`, so "nothing was checked" is no longer
  indistinguishable from "all refs passed." This is the recall-side analog of
  the critic gate — silent drift surfaced loudly.
- **Memory-triggered build hints.** `cairn update` now warns (advisory,
  non-blocking) when a reindex invalidates a memory — naming each stale memory
  by its full concept path so a user can open and review it. The warning uses
  the existing `display.warning` channel; `update` still exits 0. `update`
  gains a `--knowledge` flag so the bundle path is overridable.
- **"cairn on cairn" self-demo**, CI-gated under `-m core`
  (`tests/test_self_demo.py`): builds cairn's own source tree in an isolated
  temp DB and asserts `def`/`impact` return correct results for known symbols
  AND the resolution invariant (`exact ⟹ target_id IS NOT NULL`) holds on
  cairn's own code. The strongest dogfood — the verification contract
  demonstrated on the verifier.
- **False-positive-rate methodology post**
  (`docs/methodology-precise-vs-fuzzy.md`) — a standalone, install-free writeup
  of the precise-vs-fuzzy tradeoff with measured Python-corpus numbers: **82%
  of fuzzy results for common names are name-collision noise** that precise
  mode excludes. Linked from the README and `benchmarks.md`.

### Changed
- **Narrative repositioned to the verification contract.** README and
  `architecture.md` now lead with the 3-promise contract (every `exact` edge
  resolved; every doc symbol graph-verified by a deterministic critic; LLM
  never in the query path). Resolution-labeled edges are demoted to *evidence
  for promise #1*, not the headline — reflecting that the labeling scheme
  itself is commoditized, while the verified 5-layer stack + critic is owned
  white space.
- **Default rerank model is now `BAAI/bge-reranker-base`** (was
  `cross-encoder/ms-marco-MiniLM-L-6-v2`). The natural pair for the `bge-m3`
  embedder — same BAAI family. The change applies consistently to both
  download and reranking, so they can't split-brain.
- **Reranking auto-enables after `cairn download-reranker`.** A CLI process
  can't export an env var to its parent shell, so a successful download writes
  a persistent `~/.cairn/rerank_enabled` marker, and `rerank_enabled()` honors
  it as if `CAIRN_RERANK=1` were set. `CAIRN_RERANK=0` remains a hard kill
  switch (always wins, even with the marker). Before attempting a rerank, the
  configured model is checked for local cache presence; if missing/evicted,
  the query falls back to the hybrid (vector + BM25 + RRF) order rather than
  blocking on a download or crashing. `[semantic]` (sentence-transformers) is
  unchanged as the dependency.
- **SCIP importer BUGS entry corrected.** `docs/BUGS.md#scip-importer-fake-resolution`
  was doubly stale — its `Fix:` said "not yet implemented" and its
  `Prevention:` called the invariant test "future," when both the fix
  (`scip_importer.py:540-542`) and the tests existed. Rewritten to retract
  both claims and cite the guards. Added a "How the importer resolves edges"
  section to `docs/scip.md`.

### Fixed
- **Critic test coverage gap closed.** The critic's asymmetric contract (file
  refs block, symbol refs warn) was only tested for the file-rejects and
  real-refs-pass cases; the symbol-ref-warns path was missing. Added
  `test_unknown_symbol_ref_warns_not_blocks`. Added a partial-stale test
  (`0 < fraction < 1`) and an exception-path test for the STALE flag's
  `isinstance` guard, plus an invariant test that runs the `exact ⟹ target_id`
  SQL over importer-populated data (the hand-seeded invariant's own docstring
  admitted it couldn't catch the importer path).
- **CI: reranker success-path test was environment-dependent.**
  `test_rerank_resorts_by_fake_model_score` passed locally (a real model was
  cached) but failed in CI (no model) because the proactive cache guard
  short-circuited the fake-model path. Fixed by stubbing the cache check so
  the test is cache-independent.

### Removed
- _Nothing yet._

## [0.6.1] - 2026-08-07

> **Focus:** post-audit hardening — incremental reindex correctness repairs
> and a full code↔docs reconciliation. No user-facing API changes.

### Added
- **Vertical-rail flow UI for `cairn init` and `cairn build`.** Both commands
  now render a clack-style vertical rail — `┌` open, `│` spacers between
  groups, green `◆` step markers, animated sub-steps (`Scanning files`,
  `Parsing code`, `Resolving refs`, `Persisting graph`) that settle in place,
  and a guaranteed `└` close. Counts and durations in value positions are
  highlighted (bold blue), while paths and identifiers are left unstyled. The
  renderer is encoding-safe (ASCII fallback for cp1252/non-UTF-8 terminals),
  no-op-robust (reordered/dropped progress events can never raise from the
  renderer), and closes cleanly on every exit path including exceptions
  (`✗ … — failed`, `└ Failed`). `cairn build` keeps its existing summary
  panel; the rail replaces only its progress rendering. `cairn init` no
  longer passes `verbose=True` to `build_graph`, so the per-file `print()`
  noise the rail replaces is gone. `cairn build -v` renders the rail as plain
  sequential lines (no live region) so verbose output can't corrupt it.
- **Hybrid SCIP / tree-sitter indexing.** `cairn build` can now consume
  pre-built SCIP (Sourcegraph Code Intelligence Protocol) indexes for
  languages where compiler-grade symbol bindings beat tree-sitter's
  heuristic resolver (Kotlin, Java, TypeScript, ...). Declare each language's
  index in `cairn.json` under `scip` (e.g. `{"scip": {"kotlin":
  "build/scip/kotlin.scip"}}`); at build time cairn skips tree-sitter for
  languages whose index exists and imports the SCIP data instead, producing
  **exact** cross-file call edges. A missing or undeclared index falls back
  to tree-sitter for that language — both can coexist in one workspace.
  Cairn is a consumer of SCIP indexes, never a producer (generate them
  out-of-band with `scip-kotlin`/`scip-typescript`/etc.). See `docs/scip.md`.
  - New optional `[scip]` extra: `pip install cairn-intel[scip]` (depends on
    the real `protobuf` runtime; no PyPI package ships SCIP bindings, so a
    vendored generated stub is checked in at
    `src/cairn/parsers/_scip_pb2.py` — regenerate via
    `scripts/regen_scip_pb2.sh`).
  - `cairn config` now echoes the resolved SCIP config + whether each index
    file exists.
  - `cairn import-scip` gains a `--format` flag (`proto` default, `json`
    legacy).
  - `symbols.source` column (`'tree_sitter'` or `'scip'`) records provenance;
    NULL on legacy rows is treated as `tree_sitter`. Run `cairn build` once
    after upgrading to populate it.
  - Incremental updates (`cairn update`, file watcher, MCP catch-up) fall
    back to tree-sitter for an edited SCIP-covered file (bounded, self-healing
    staleness — the next full build restores `source='scip'` once the index
    is regenerated).
- **Automatic SCIP index generation (bounded, opt-in).** When `cairn.json`
  declares a SCIP index for a language but the file is *missing*, and a known
  indexer is on `PATH`, `cairn build` runs the indexer once to produce it
  before importing — the one bounded exception to "cairn never generates
  indexes". An existing index is never rebuilt; a missing/failing/timeout
  indexer logs (under `-v`) and falls back to tree-sitter for that language, so
  generation never breaks the build. Known indexers: `scip-swift` (Swift),
  `scip-java` (Java **and** Kotlin — scip-kotlin is merged in and deprecated),
  `scip-typescript` (TypeScript/JS), `scip-python` (Python, npm pkg),
  `scip-go` (Go), `rust-analyzer scip` (Rust). Dart/PHP indexers exist but lack
  an `--output` flag, so they're generate-out-of-band only. See `docs/scip.md`
  § "Automatic generation".
- **Portable `.kg` database.** The code graph now stores file paths
  **repo-relative** (`files.path`, `parse_errors.file_path`,
  `skipped_files.path`, `pending_sync.path`) and `repos.path` **workspace-
  relative**, so the `.kg` SQLite file is shareable across machines — copy it
  into the recipient's `~/.cairn/<key>/` store (or point `CAIRN_DB` at it) and
  queries resolve against the local workspace. Paths are reconstructed to
  absolute only at disk-I/O time (source reads, freshness checks) via the new
  `scanner.resolve_file_path` chokepoint. **Run `cairn build` once after
  upgrading** to convert an existing absolute-path DB to relative form;
  un-rebuilt DBs keep working until then (read paths tolerate both forms).

### Changed
- **SCIP / tree-sitter coexistence (replaces hybrid skip).** `cairn build` no
  longer skips tree-sitter for SCIP-covered languages. Both sources now run:
  tree-sitter parses every file (providing modifiers, body, inheritance edges,
  parent_scope that SCIP can't emit), then SCIP's exact-resolution edges and
  richer qualified_name are merged onto the tree-sitter symbol rows. The result
  is one row per symbol (`source='merged'`) carrying the strengths of both —
  no query-layer dedup needed. Tree-sitter's `implements`/`extends` edges
  survive the merge (SCIP has no inheritance role); its fuzzy `calls` edges are
  replaced by SCIP's exact ones. Matching by `(file_id, name, line_start)` with
  name normalization (e.g. `greet()` → `greet`).
  - **Per-language fallback:** when an indexer's symbol names don't match
    tree-sitter's (merge rate ~0, e.g. scip-swift's opaque USRs), coexistence
    duplicates are harmful — two disconnected graphs for the same logical
    symbol break `get_callers` for both name forms. The build detects the zero
    merge rate and reverts that language to pure-SCIP (removes tree-sitter
    symbols, keeps SCIP intact). Languages whose indexers have human-readable
    descriptors (scip-java, scip-typescript, scip-python, scip-go) keep the
    coexistence merge. Validated end-to-end against real scip-java 0.10.4
    (4/7 symbols merged) and scip-swift 0.1.2 (reverted to pure-SCIP).
- **`cairn upgrade` now uses PEP 440 version comparison and themed output.**
  The install/update flow no longer relies on naive string equality, so
  pre-release (`rc`), post-release (`.post1`), and local-segment (`+local`)
  versions compare correctly. Output switched from raw `click.echo` to the
  shared `display.*` helpers (`✓`/`⠿`/`!` glyphs) for consistency with the
  rest of the CLI. Install-method detection (uv/pipx/pip) and the `--check`
  flag are unchanged.
- **`packaging` is now a declared direct dependency** (was transitive via
  pip/setuptools). Required for the PEP 440 comparison in `cairn upgrade`.
- **README rewritten to lead with PyPI install.** The from-source build/wheel
  and bootstrap-script framing is retired from the user path; a new
  **Upgrading** section documents `cairn upgrade` / `--check` / `cairn version`.

### Fixed
- **SCIP `project_root` now handles `file://` URLs.** scip-swift writes
  `Metadata.project_root` as `URL(fileURLWithPath:).absoluteString`
  (`file:///abs/path`); the importer treated it as a relative path (joined it
  verbatim onto the workspace root) and silently mis-attributed every Swift
  document to the wrong repo id. The value is now scheme-stripped before
  resolution, so absolute paths, workspace-relative paths, and `file://` URLs
  (including the `file://localhost/` form) all resolve correctly.
  (Found by validating against real scip-swift output.)
- **SCIP importer no longer crashes on file-level occurrences.** A reference
  with no enclosing definition (top-level code in a Swift `main.swift`, a
  reference before any definition) used to insert `edges.source_id = NULL`,
  violating the NOT NULL FK and crashing the whole import. Now skipped,
  matching the tree-sitter path's "file-level call with no owning symbol"
  handling. (Found against real scip-swift output.)
- **SCIP `Document.language` now falls back to the file extension.** scip-java
  0.10.4 emits an empty `language` field for both Java and Kotlin documents;
  the importer stored `'scip'`, breaking the hybrid skip logic (which keys off
  `files.language`). The language is now derived from the extension when the
  document omits it, and normalized to lowercase (scip-swift emits `"Swift"`).
  (Found against real scip-java output.)
- **README documented `scripts/install.sh` flags that the script does not
  support.** The README listed `--agents`, `--scope`, and `--no-agents`;
  the script only supports `--semantic` and `--venv`. The from-source
  bootstrap block has been removed from the user-facing README.

### Removed
- _Nothing yet._

### Audit findings fixed (code↔docs reconciliation)
- **README/quickstart recommended `cairn update` as the first command**, but it
  parses nothing on a fresh clone (`git diff HEAD` is empty). Switched to
  `cairn build` for the first run.
- **README's `--client claude,cursor` install example failed** under Click
  `multiple=True`; fixed to repeated `--client`.
- **`opencode` was installable but not removable via `--client`** — added to
  both uninstall `click.Choice` lists.
- **Skill `cli-fallback.md` documented a non-existent `compass flow-gaps
  --as-workflow` flag** — removed.
- **Stale `_INSTRUCTIONS_BODY` install template** regenerated three wrong
  claims into every fresh AGENTS.md/CLAUDE.md (ANN backend "opt-in" vs the
  on-by-default code, `recall_memory` "substring-only" vs multi-token + semantic
  fallback, non-canonical layer breakdown). Synced with the committed AGENTS.md.
- **"wiki generate is critic-gated" was false** — it runs the critic but still
  writes. Scoped the safety guarantee to `compass generate` / `compass flow`.
- **MCP `get_callers`/`get_callees` documented with `kind=` filter the wrappers
  don't expose** — scoped to library/CLI layer.
- **"cairn update does not rebuild derived indexes" was false** (already fixed
  in code above) — docs updated.
- **`configuration.md` SCIP row claimed tree-sitter is "skipped"** — rewritten
  to the actual coexistence-then-merge model; stale `scip-kotlin` reference
  corrected to `scip-java`.
- **`architecture.md` mislabeled the 9th graph tool as "a blast-radius helper"**
  — it is `visualize_graph`. Also documented the C/C++ scanner gap.
- **Version drift**: README Status `v0.5.3` and SECURITY supported-versions
  `0.5.x` refreshed to `0.6.x`; `architecture.html` "26 tools" → "27 tools".

## [0.6.0] - 2026-08-05

> **Focus:** `install-agents` gets an interactive checkbox picker, and
> `scripts/install.sh` no longer silently mis-installs semantic-search deps
> or wires up AI-client hooks that fail on every invocation.

### Added
- **Interactive checkbox picker for `cairn install-agents`.** Replaces the
  old comma-separated free-text prompt with an arrow-key navigable,
  spacebar-toggle checklist (via `questionary`) of detected AI clients,
  pre-checked for the ones not yet wired up. Styled with cairn's own CLI
  color theme (cyan question, green selected, yellow pointer, dim
  instructions). Both Ctrl+C and Ctrl+D abort cleanly with a single
  consistent message; `--yes`/`--client`/non-TTY paths are unchanged.

### Changed
- **`scripts/install.sh` no longer wires AI coding clients.** Installing
  cairn and wiring agents are now separate steps -- run `cairn
  install-agents` afterward (interactively, or with `--client`/`--scope`).
  The install.sh flags `--no-agents`, `--agents`, and `--scope` are removed
  as a result.
- **Progress bars share one implementation across TTY and non-TTY output.**
  `display.progress_bar()`'s rich-backed path previously patched ad-hoc
  attributes onto a `Progress` instance at runtime; the non-TTY path
  implemented an unrelated class from scratch. Both now expose the same
  small, explicit interface, and `cairn embed --install-deps`'s
  install-progress indicator goes through this shared mechanism too instead
  of its own hand-rolled status line.

### Fixed
- **`scripts/install.sh --semantic` installed semantic-search deps into the
  wrong location** (the tool's own venv, or system Python) instead of the
  shared lib dir (`~/.cairn/lib`) cairn's runtime actually resolves deps
  from -- the deps it installed were invisible to `cairn embed`. It now
  delegates to `cairn embed --install-deps`, the same code path cairn uses
  internally, honoring `CAIRN_LIB`/`CAIRN_HOME` overrides.
- **Non-TTY output (CI logs, `cairn build | tee`) could get corrupted with
  raw carriage-return bytes** during the semantic-deps install step -- it
  wrote `\r`-updated status lines unconditionally instead of checking
  whether stdout was a terminal.
- **`install-agents` wrote AI-client hook commands pointing at a
  nonexistent Python module** (`src.hooks.claude_hooks` instead of
  `cairn.hooks.claude_hooks`), so every PostToolUse/Stop hook it wired up
  silently failed with `ModuleNotFoundError`. `uninstall-agents` still
  recognizes and removes hooks written by the old, broken path.

## [0.5.3] - 2026-08-03

> **Focus:** fixes `cairn serve` boot hang that prevented Claude Desktop (and
> other MCP clients) from connecting to cairn. The boot catch-up was
> re-discovering every file as "changed" on every startup, blocking the MCP
> stdio loop past the client's connect timeout.

### Fixed

- **`cairn serve` hung for 20+ seconds on boot, causing MCP clients (Claude
  Desktop) to time out and drop the connection.** The boot catch-up
  (`ensure_fresh_force` → `_detect_changed`) queried the `files` table with
  `WHERE repo_id = '<repo_name>'`, but `cairn build` stores `repo_id=''` for
  single-repo workspaces. The query returned nothing, so every file looked
  "new" and the watcher re-indexed the entire workspace on every startup
  (20s+ on a 71k-symbol workspace). The MCP stdio loop didn't start until the
  catch-up finished, so the client's `initialize` request sat unread past its
  connect timeout. `_detect_changed` now falls back to a repo_id-agnostic
  lookup when the named query returns nothing (same fix pattern as the
  `cairn update` repo_id mismatch in 0.5.1), and handles both relative and
  absolute stored paths. Boot catch-up now finds only genuine deltas (0 files
  when the graph is up to date) instead of re-discovering all files.

## [0.5.2] - 2026-08-03

> **Focus:** semantic dependency persistence + embed-backend visibility.
> `cairn embed` no longer silently falls back to the hash embedder when
> `sentence-transformers` isn't installed — it now warns, and the one-time
> `cairn embed --install-deps` installs into a shared lib dir that survives
> tool reinstalls.

### Added

- **Shared semantic-deps directory (`~/.cairn/lib`).**
  `cairn embed --install-deps` now installs torch + sentence-transformers + numpy
  into `~/.cairn/lib/` using `pip install --target`, rather than into the
  tool's isolated venv. The shared lib is prepended to `sys.path` at import
  time (`paths.py`), so every `cairn embed` / `cairn serve` / `cairn semantic` finds
  the deps there regardless of which venv `cairn` runs in. This means a single
  one-time download persists across `uv tool install --force` reinstalls,
  upgrades, and venv resets — the deps are never silently lost.

- **Embed-backend visibility in `cairn config`.**
  `cairn config` now shows the resolved embedding backend and model, so a user
  can see — right after install, before any embed — whether they're getting
  real embeddings (`BAAI/bge-m3  (backend: local)`) or the dep-free hash
  fallback (`hash-256-v1  ⚠ fallback (sentence-transformers not installed)`).

- **Fallback warning in `cairn embed`.**
  When `sentence-transformers` isn't installed and the backend silently falls
  back to `hash`, `cairn embed` now prints a prominent warning with the one-time
  fix (`cairn embed --install-deps`). Previously the only signal was the model
  name (`hash-256-v1`) in the progress bar.

## [0.5.1] - 2026-08-03

> **Focus:** fixes `cairn update` — incremental re-indexing was broken in five
> coupled ways, affecting every workspace (not just edge cases). With these
> fixes, `cairn update` → `cairn embed` correctly detects code changes, re-indexes
> the changed files, and re-embeds them.

### Fixed

- **`cairn update` detected zero changed files on non-git / no-commit repos.**
  `_changed_source_files` ran `git diff --name-only HEAD`, which exits
  non-zero (and is swallowed as "no changes") when the workspace isn't a git
  repo or has no commits yet. Added a size/mtime fallback against the `files`
  table — the same signal `cairn sync` uses — so detection works without git.
- **Repo-name mismatch between `cairn build` and `cairn update`.** `build_graph`
  stores `repo_id=''` for single-repo workspaces (`workspace='.'` has no
  relative-path component), but `reindex_paths` looked up files by the
  inferred repo name (`'cairn'`). The lookup missed the row, skipped the
  delete of stale symbols, and the re-insert then FK-violated. The lookup now
  keys on file path (the stable identity) and uses the stored repo_id for
  downstream inserts.
- **Path-form mismatch (relative vs absolute).** Build stores repo-relative
  paths (`service.py`); reindex received absolute paths. The lookup now tries
  the absolute path, the repo-relative form, and the basename.
- **`DELETE FROM symbols` failed when embeddings existed.**
  `embeddings.symbol_id REFERENCES symbols(id)` — embeddings weren't cleared
  before the symbol delete, so any previously-embedded repo (the common case)
  hit `FOREIGN KEY constraint failed` on every `cairn update`. Embeddings for the
  file's symbols are now deleted first; `cairn embed` repopulates them.
- **`insert_parse_error` FK-violated when the repo wasn't in `repos`.** The
  error-recording path (which runs when a re-indexed file fails to parse)
  inserted into `parse_errors.repo_id`, FK-referencing `repos.id` — but the
  repo row might not exist during incremental reindex. `insert_parse_error`
  now ensures a repos row exists (idempotent `ON CONFLICT DO NOTHING`) before
  the insert, so a parse error is recorded rather than masked by a secondary
  FK failure.

## [0.5.0] - 2026-08-03

> **Focus:** broader language coverage (Go), richer edge semantics
> (service-topology), and making cairn's defining differentiators
> (resolution labels, the deterministic critic, memory refs-verification)
> the headline. Verified end-to-end on a 930-file / 9,504-symbol Android
> (Kotlin) repo and a fresh-install + MCP connection smoke test.

### Added
- **Go parser** (`tree-sitter-go`): structs, interfaces, type aliases,
  functions, methods (with receiver type as `parent_scope`), call expressions,
  and imports. Brings supported languages to nine.
- **Service/topology edges** (`http_call`, `service_call`): a post-parse pass
  detects HTTP client calls (`fetch`/`axios`/`http.Get`/OkHttp/Retrofit) and
  emits edges to the external target. `get_callers`/`get_callees` gain a `kind=`
  filter; `impact_analysis`/`trace_flow` follow structural edges by default
  (`calls`/`extends`/`implements`) and exclude service edges unless opted in via
  `include_service_edges=True` — preserving the precise-by-default identity.
- Configurable cross-repo namespace map: `repo_namespaces` key in
  `cairn.json` (and `CAIRN_REPO_NAMESPACES` env override) drive
  `cross_repo_deps`. Falls back to the built-in default map; a malformed value
  never breaks the build. `cairn config` now prints the resolved map and its source.
- `cairn eval --queries PATH` flag to point the retrieval harness at a custom
  ground-truth set.
- `cairn compass generate --dry-run` / `--show-rejections` and
  `cairn wiki generate --dry-run` / `--show-rejections`: run generation + the
  deterministic critic and print the verdict (errors/warnings/quality) without
  writing. The wiki generator is now critic-gated too. MCP `generate_flow`
  surfaces rejection reasons.
- `memory_digest` (MCP) and `cairn memory digest` / `search` / `list` (CLI) now
  show a live `refs-verified` fraction per memory (recomputed against the graph
  each call). `recall_memory` refactored to a single shared connection.
- `docs/benchmarks.md` — methodology for retrieval quality (`cairn eval`) and
  performance/scaling (`cairn bench`), including the precise-vs-fuzzy
  false-positive methodology.
- `docs/examples/resolution-walkthrough.md` — a concrete worked example of
  precise vs fuzzy querying and ambiguous-dispatch hops.
- `docs/architecture-overview.md` + `architecture.html` — big-picture system
  architecture with 11 rendered flow/sequence/ER diagrams.
- Resolution-flow diagram in `docs/architecture.md § Resolution model`.

### Changed
- **Positioning:** the README now leads with "Resolution-labeled edges" — the
  `exact`/`ambiguous`/`unresolved` taxonomy and precise-by-default rule move
  from a buried architecture note to the headline value prop.
- Reconciled the MCP tool count to **26** consistently across README, AGENTS.md,
  and all docs (was "24" in several places); fixed `explore` being misclassified
  out of the graph layer. Canonical grouping: graph (9), knowledge base +
  compass (5), memory (7), knowledge (5).
- `docs/configuration.md` updated to document the `cairn.json` workspace
  config file (previously claimed "no config file").

### Fixed
- `DEFAULT_QUERIES_PATH` in `eval.py` resolved to `src/tests/eval/queries.yaml`
  (nonexistent). Now resolves to the repo-root `tests/eval/queries.yaml`
  (development) or the in-package layout (sdist). `cairn eval` no longer silently
  reports 0 samples.

## [0.4.0] - 2026-08-02

> **This is the first release with a changelog.** Items below describe the state
> of cairn at `0.4.0`, reconstructed from project history; future releases
> will append entries incrementally.

### Added

- **MCP server** exposing **24 tools** across 5 layers, transportable over stdio
  (default) or SSE/streamable-http:
  - **Graph layer (9 tools):** `find_definition`, `get_callers`, `get_callees`,
    `impact_analysis`, `explore`, `semantic_search`, `search_symbols`,
    `cross_repo_deps`, `visualize_graph`.
    `explore` is the recommended first call — it aggregates the graph layer into
    one response (matching symbols' verbatim source, inter-symbol call paths
    including ambiguous dispatch hops, and a blast-radius summary).
  - **Compass + knowledge base (2 tools):** `ask_compass`, `get_compass`.
  - **Memory (7 tools):** including `record_memory`, `recall_memory`.
  - **Knowledge (5 tools):** including `search_knowledge`.
  - **Router (1 tool).**
- **Structural code graph** built on **tree-sitter**, with parsers for
  **8 languages:** Kotlin, Java, Python, Swift, TypeScript, JavaScript, Dart,
  and Objective-C.
- **Resolution-aware querying:** `get_callers`, `get_callees`, and
  `impact_analysis` support a precise-vs-fuzzy mode toggle (`fuzzy=True`).
  Precise mode follows only edges the resolver pinned to exactly one definition
  (ground truth for blast radius); fuzzy mode returns a candidate list for
  auditing and dead-code hunting. Every result carries a `resolution` label:
  `exact` (trusted), `ambiguous` (multiple candidates, resolver declined to
  guess), or `unresolved` (external/stdlib).
- **Optional semantic search** via sentence-transformers, installable through
  the **`[semantic]`** extra (`pip install cairn-intel[semantic]`). Pulls
  torch/sentence-transformers and numpy; the default install remains
  zero-network and torch-free. `semantic_search` defaults to RRF fusion
  (BM25 + vector) and also powers the optional rerank stage
  (`CAIRN_RERANK=1`).
- **Native ANN index** via the sqlite-vec loadable SQLite extension, opt-in
  through the **`[ann]`** extra and `CAIRN_ANN_BACKEND=sqlite-vec`. Separate
  from `[semantic]` since it only matters at real corpus scale; the brute-force
  cosine scan remains the default for small/medium repos.
- **LLM task queue** for agent-decoupled compass/wiki synthesis. Cairn never
  calls an LLM directly; instead it queues synthesis tasks
  (`cairn task list` / `show` / `claim` / `complete`) that an external agent fulfils.
  A deterministic critic fact-checks every result — only graph-verified
  files/symbols are allowed.
- **CLI** (`cairn`) with a full fallback surface mirroring the MCP tools, plus
  `cairn install-agents` and `cairn uninstall-agents` for wiring cairn into local
  AI coding clients (MCP configs, skills, commands, and optional git hooks).
- **OKF knowledge files** stored under `.knowledge/`: `compass/` (module
  navigation guides), `wiki/` (architectural documentation),
  `memory/tribal/` (decisions, patterns, mistakes), and ephemeral
  `memory/raw/` + `memory/drafts/` scratch areas.
- File-watching live updates via the **`[watch]`** extra (`watchdog`).
- **First-class OKF v0.2 frontmatter families** parsed on read: `sources`,
  `verified`, `status`, `stale_after`. These are now named `OKFConcept` fields
  rather than silently landing in `extensions`, and a bare `verified` mapping is
  normalized to a one-element list per spec §11. (cairn does not yet
  *produce* `Attested Computation` concepts, but the parser tolerates the type
  per spec §4.1.)

### Changed

- **OKF output upgraded from v0.1 to v0.2** (Google's Open Knowledge Format,
  `GoogleCloudPlatform/knowledge-catalog/okf/SPEC.md`). A concept's last
  content change is now emitted as `generated: { by, at }` rather than the v0.1
  bare `timestamp`; the actor follows the spec §7 `<producer>/<version>` form
  (e.g. `cairn/0.4.0`). Legacy v0.1 files with a bare `timestamp:` are
  still read on input via the spec §13.1 fallback, so existing `.knowledge/`
  trees migrate lazily to v0.2 the next time cairn rewrites them.
- **`mcp>=0.9` is now a core dependency.** The SSE/streamable-http transport
  plus its `uvicorn`/`starlette` runtime are bundled in `mcp>=0.9`, so they ship
  with the default install — the legacy `[sse]` extra that older `mcp` versions
  required was removed upstream and is no longer used here.

### Fixed

- **Kotlin `operator fun invoke` call edges.** Bare calls of the standard
  Android UseCase idiom (`someUseCase(params)` against a DI-injected property)
  previously resolved to the *local property* in the calling file rather than
  the invoked class, returning 0 callers regardless of real usage. The parser
  now **retargets these bare-call edges to the callee's declared type.**
  (A narrower gap remains for `this.someUseCase(params)` with an explicit
  receiver — cross-check with `fuzzy=True` or a grep if that shape looks
  under-reported.)
- **`search_symbols` substring / camelCase matching.** FTS5's `*` wildcard is
  prefix-only and the `unicode61` tokenizer does not split camelCase, so
  patterns like `*UseCase*` — or even a bare `UseCase` — previously matched only
  names literally starting with `UseCase`. The tool now **unions in a
  `LIKE`-based substring pass for non-prefix patterns**, so wildcards and
  substring queries work on both underscored and camelCase names.
