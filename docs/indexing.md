# Indexing: how code gets into the graph

← [README](../README.md)

Read this when you're touching the build path, the resolver, or wondering
what `cairn build` / `cairn update` actually do. The engine lives in the
`cairn-build` crate (scanner, builder, resolver, incremental) with
per-language extraction in `cairn-parse`.

![The full build pipeline: the build lock, scan, staging store, parse, insert, resolve and derive stages, then the swap that publishes the staging store](diagrams/build-pipeline.svg)

## Preview first (`cairn census`)

`cairn census` scans the workspace with the same rules as a build and prints
what would be indexed: files per language, skipped files, tests, fixtures,
generated files and SCIP state. It can add excludes for generated and fixture
paths to `cairn.json`. See [cli-reference.md](cli-reference.md#cairn-census).

## Full build (`cairn index` / `cairn build` / `cairn init`)

`cairn index` and `cairn build` run the same pipeline and give the same graph.
`index` prints each step and ends with route and link counts; `build` keeps its
own options and output.

Entry: `cairn-build` `builder.rs::build_graph`, run under the store's
`build_lock`. Ordered stages:

1. **Scan** — `scanner.rs`
   - repo discovery finds `.git` subdirectories (single-repo fallback when the
     root is itself a repo; `cairn.json` `include_nested_repos` opts nested
     repositories in under prefixed ids).
   - Per file, a 4-layer filter: default skip-dirs → gitignore (nested) →
     `cairn.json` `exclude` globs → 1 MB size cap. `include` overrides the
     first three, never the cap.
   - Every file hashed (SHA-256). Skips are audited into `skipped_files`
     with reasons: `default_skip`, `gitignored`, `config_exclude`,
     `size_cap`, `minified_asset`, `stat_error`, `parser_unavailable`.

2. **Register repos** — upsert `repos` rows, infer dominant language, pull
   `git_remote`.

3. **Clear** — a `--repo` rebuild deletes that repo's files/symbols/edges/
   imports and any stored code vectors; incoming cross-repo edges are nulled
   to `unresolved`. Crash recovery: `repo_build_state` marks an in-progress
   rebuild and is cleared only on completion. A full build skips the clear
   entirely — it fills a fresh staged store.

4. **Parse** — `cairn-parse` on a rayon pool (`CAIRN_WORKERS`, default cpu
   count, clamped 1–256); scan order is restored with a stable sort before
   any insert, so output is independent of parse completion order. 15
   languages: python, typescript, javascript, java, kotlin, swift, go, dart,
   csharp, c, cpp, objc, php, ruby, rust. Each parser returns a `ParsedFile`
   (symbols, edges, imports). The TypeScript and JavaScript parser adds
   declared types and NestJS routes.

5. **Insert** — write `files`, `symbols` (`source='tree_sitter'`),
   `imports`, `edges` (unresolved at this point), `rationale`, and for
   TypeScript and JavaScript `type_facts` and `routes`.

6. **Resolve** — `resolver.rs`. Priority tiers per edge, first tier with
   candidates wins:

   | Tier | Basis |
   |---|---|
   | 0 | type-aware receiver dispatch (walks ancestors) |
   | 1 | same file |
   | 2 | import-aware (direct + containing import match) |
   | 3 | same repo |
   | 4 | global |

   Labels written to `edges.resolution`:
   - `exact` — one candidate; `target_id` set.
   - `ambiguous` — several candidates; `target_id` NULL, `target_name` kept
     for fuzzy queries.
   - `unresolved` — no candidates (stdlib/external).

   A TypeScript or JavaScript call whose receiver has a known declared type
   skips these tiers and is resolved by that type alone, see
   [below](#declared-types-routes-and-inferred-links).

   Rust (the generic tier, no import or type inference) never walks these
   tiers by name. A Rust call resolves only when its syntax pins the target:
   `self.m()`, `Self::f()` and `Type::f()` bind to the one member of that
   type (`receiver`), and a bare `f()` binds to the one free function `f` of
   the same file (`same_file`). A call through a `use` or a spelled module
   path (`crate::store::open()`, `store::open()` after `use crate::store`)
   binds to the one free function of that name in the file that is that
   module — `src/store.rs` or `src/store/mod.rs` of the same crate for
   `crate::`, of the crate directory named like the path root otherwise
   (`import`). A method call on any other value, a `self::` / `super::`
   path, a glob import and a re-export stay `unresolved` — never
   `ambiguous`, never a name-only guess; a SCIP index covers those.

   A candidate declared directly inside a function or method is nameable
   only from its own file: every tier ignores it for a reference in another
   file, so a call to an external `run()` never binds to some test's nested
   `run`.

   Each `exact` edge records the tier that pinned it in
   `edges.resolution_basis`: `receiver`, `same_file`, `import`,
   `same_repo` or `global` (NULL for structural, import and SCIP edges).
   `same_repo` and `global` rest on name uniqueness alone — the one
   definition of that name was picked without a type or an import backing
   it. `cairn report` counts them per language as `exact_name_only`.

   The resolver also stores its signals on the edge (`ref_name`,
   `receiver_type`, `call_arity`) so incremental repair can re-resolve
   with the same inputs.

7. **SCIP and links** — configured SCIP indexes replace the links of the files
   they cover. An index file that exists is used. A build starts an indexer,
   for a missing file or an old one under `scip.generated`, only while
   `CAIRN_SCIP_COMMANDS` is set, see
   [cli-reference.md](cli-reference.md#cairn-index). Then `links.rs::rebuild`
   fills `inferred_links`, at most 200,000 rows.

8. **Derived indexes** — `cairn build --with-closure` materializes
   `transitive_edges` (multi-hop calls at O(1), keyed
   `(source_id, target_id, distance)`); the precomputed impact
   index is a separate step, `cairn dataflow build` (capped by
   `--max-symbols` / `CAIRN_DATAFLOW_MAX_SYMBOLS`, default 2000).

9. **Persist** — a full build always writes into a fresh staged store
   (`<db>.tmp`) and atomically swaps it in under the build lock, carrying
   the telemetry tables and the vectors of documents, knowledge and memories
   across (the [links of entries](#links-of-entries) are updated after the
   swap); `--staging` only adds the before-swap hook
   (empty-build refusal, closure with `--with-closure`, checkpoint) and
   cannot be combined with `--repo`. A `build_runs` row records timings
   and resolution stats.

No stage creates vectors. Code is found by
[word search](cli-reference.md#word-search), which reads the symbol and file
rows, and `cairn embed` covers documents, knowledge and memories only
([cli-reference.md](cli-reference.md#embeddings)).

## Declared types, routes and inferred links

This applies to TypeScript and JavaScript only.

**Declared types.** The type of a receiver is known when it is written for a
constructor-injected property, a class field, a parameter or a variable, or
when the value comes from `new SomeClass()`. `T | null`, `T | undefined` and an
optional `T` count as `T`. `any`, `unknown`, a type parameter, an inline object
type and a union of several types do not count; such calls use the tiers
above.

| Declared type | Result |
|---|---|
| concrete class | one `exact` link to its method, or to the nearest indexed parent class that has it |
| interface or abstract class | no exact link; one inferred link per method that an implementation would run |
| library, built-in or array type | `unresolved`, visible only with `--fuzzy` |

The call is never linked by method name alone. So `this.items.findAll()` in a
controller leads to the injected service and not to the controller's own
`findAll`. The type is the one the file declares or imports. If the import does
not select one indexed type, there is no link.

**Inferred links.** An implementation is a class that names the type in
`implements` or `extends`, directly or through other indexed types. A class that
only has matching methods is not one. One implementation is still inferred,
never `exact`. NestJS module providers are not read, so all implementations are
listed. Inferred links live in their own table, not in `edges`. Only `callers`,
`impact`, `story`, `index` and their MCP versions and `explore` show them, always
marked; the dashboard's database page shows only the row count of the table.

**Routes.** `@Get`, `@Post`, `@Put`, `@Patch`, `@Delete`, `@Options`, `@Head` and
`@All` on a method of a class with `@Controller` give a route, such as
`POST /items/bulk`. Lists of paths give one route per combination of controller
and method path. A path that is not a plain string is shown as its source text.
A global prefix or version is not added.

**Limits**

- A type alias or an enum as declared type gives no link.
- A field declared in a parent class is not a known type when a subclass uses
  it through `this`. Such a call keeps its name-based link, which can be wrong.
- A call typed as a concrete class ignores subclasses that override the
  method.
- A generic interface or abstract class (`Repo<User>`) gives no inferred link.
  A generic concrete class resolves as usual.
- `tsconfig` path aliases are not read, so a type imported through one gives no
  link. A path such as `src/items/items.service` works when it names an indexed
  file.
- A type written through a namespace import (`import * as ns`, then
  `implements ns.Repo` or `extends ns.Base`) gives no inferred link.
- One file gives at most 1,000 routes: the first 1,000 path combinations count,
  in source order, and later ones are left out. A path longer than 2,000
  characters gives no route, but it counts. So does a path that a list repeats.
- An index holds at most 200,000 inferred links. Calls are taken in order of
  repository, file path and line, so calls after the cut have none, and
  `callers`, `impact` and `story` can miss their implementations. `index`,
  `build`, `init`, `sync`, `update` and `import-scip` then print a line on
  stderr. The refresh before a query does not, and a `sync` without changes
  does not repeat it.
- A story traces at most 200 NestJS routes, see
  [cli-reference.md](cli-reference.md#cairn-story).
- Route decorators count only by their bare names. `@nest.Get()` and a renamed
  import of `Get` give no route.
- A call with an exact SCIP link has no inferred links. When the SCIP index
  links the call to the interface itself, the implementations are not shown.

**Tables.** A full build creates three tables. An index without them is an
older index: it works as before, and `cairn index` adds them.

| Table | Holds |
|---|---|
| `type_facts` | what each file says about types: receivers, `extends`, `implements`, abstract methods |
| `routes` | HTTP method, path, decorator line and handler |
| `inferred_links` | call site, method that may run, declared type and implementing class |

## Incremental update (`cairn update`)

Entry: `cairn-build` `incremental.rs::incremental_update`, which takes the
build lock before opening its connection. `cairn update --file` opens the
store the same way (`cairn-store` `swap.rs::open_locked`): while any build or
update holds the lock it refuses with the "Cannot acquire build lock" error
instead of racing the swap. `cairn embed` opens a pinned store and re-takes
the lock per batch, so a long embedding run interleaves with builds rather
than blocking them for its whole duration.

## Freshness probe (read-path drift detection)

Every CLI read opens the store through `incremental.rs::detect_changed`
(via the CLI's refresh probe) before querying: indexed files are compared by
stat (size + mtime, 0.5 s tolerance) and only stat-drifted candidates are
content-hashed; the new-file walk (`scanner.rs::iter_files_walk`) walks paths
without reading or hashing file bytes. Back-to-back reads within a short
fixed window (`PROBE_DEBOUNCE_SECS`) skip the walk entirely via the
`<db>.probe` stamp — a read that leaves drift unrepaired never stamps, so
the next read retries.

A pre-read repair writes only a registered workspace's store or the current
workspace's home-default store; an unregistered `--db` is read as-is behind
a `Stale graph: … not refreshed` banner, and `CAIRN_READ_ONLY` disables the
repair entirely. When the repair fails on individual files, the read still
answers from the graph behind `Stale graph: refresh failed: …` (exit 0); a
store-level fault (a failed transaction, commit, or resolver pass) is an
error instead (exit 1).

- **Change detection**, per repo: `--diff-ref A..B` runs
  `git diff -z --name-only A..B`, filtered to indexed extensions like the
  flag-less mode; otherwise `git diff -z --name-only HEAD`
  plus `git ls-files -z --others --exclude-standard` (new untracked files),
  filtered to indexed extensions. Without git, size/mtime drift (0.5 s
  tolerance) is compared, and a drifted mtime whose content hash is
  unchanged only refreshes the stored stat. `--file <path>` reindexes one
  file.
- **Reindex** (`reindex_paths`): per changed file, in one transaction —
  snapshot old symbol names, delete the file's rows (edges, imports, symbols,
  rationale, and any code vectors of those symbols), re-parse and re-insert if
  the file still exists.
- **After**: the resolver re-runs per repo; `repair_incoming_edges`
  re-resolves edges in *other* files that pointed at deleted or renamed
  symbols — unique to the incremental path — and cross-repo `imports` edges
  nulled by the delete leg are re-materialized. Files that import an added or
  deleted file are parsed again. Calls with a declared type and all inferred
  links are recomputed for the whole store, so `sync` and `update` give the
  graph a fresh `cairn index` would give, also for a store whose workspace
  folder was moved (pass it with `--db`; the default store is chosen by path).
  When a run is stopped halfway, the next `sync`, `update` or refresh that
  covers the same repositories finishes it. A file that had to be parsed again
  but could not be read is reported once and then waits: until a run can read
  it, its links can be out of date although `sync` finds no changes. A `sync`
  from one repository of an index that holds several keeps the links of the
  others.
- **What `sync` does not do**: drop indexed files that a new `exclude` or
  ignore rule covers, notice an added or deleted file that is not indexed
  itself (an imported `data.json`), come back to a file of a nested repository
  (`include_nested_repos`) whose `cairn.json` was broken when the file had to be
  parsed again, regenerate an index under `scip.generated`, or add the three
  link tables to an older index. Run
  `cairn index` for these, with `CAIRN_SCIP_COMMANDS` set for the SCIP index.
- **Vectors**: `update`, `sync` and the refresh before a query create none and
  contact no embedding server.
- **What survives a full build**: the staged swap carries the telemetry
  tables and the vectors of documents, knowledge and memories. Code vectors of
  an older index are dropped, with one line on stderr. If the build fails, the
  old index stays as it was.

## Links of entries

Documents, knowledge documents and memories are
[linked](cli-reference.md#the-knowledge-graph) to the files and symbols their
text names, so a change of the code can change the links. `init` (when it
builds), `index`, `build` (also `--repo`), `update` (also `--file`), `sync` and
the refresh before a query therefore update them after the graph, when the
build lock is released. `sync` does so also when no file changed, which picks up
entry files edited by hand.

- The update first compares the entry files and the indexed files with what the
  stored links were computed from; with no difference it writes nothing.
  Otherwise it computes all links again, so the result is the one
  `cairn knowledge rebuild` gives: a link to a renamed or removed symbol ends,
  and a name that becomes unique, or stops being unique, gains or loses its
  link.
- A failure is a warning. The index stays updated, the exit code is unchanged
  and the next `sync` tries again. Under `CAIRN_READ_ONLY` nothing is updated.

## What agents should know about resolution labels

Precise queries (`get_callers`, `impact_analysis` default) follow only
`exact` edges — ground truth for blast radius. **Empty precise ≠ unused**:
retry `fuzzy=true` before concluding a symbol is dead; fuzzy results are a
candidate list to verify, not truth. Kotlin `operator fun invoke` idioms are
handled (bare and explicit-receiver call shapes retarget correctly).

Rows in an `Inferred` section are neither: the call goes through an interface or
an abstract class, and the row names a method that may run. Count them as
possible impact, not as proof.

## Parser conformance matrix

One row per golden-fixtured language (`tests/fixtures/golden/`); every row
is green (the `cairn-parse` golden tests assert each `expected.json`) or
explicitly tier-marked with the feature gap. Regenerate with
`cargo xtask conformance-table`; `--check` fails when the committed table
drifts from the fixtures.

<!-- conformance:begin (generated by cargo xtask conformance-table) -->

| Language | Golden | Symbols | Edges | Imports | Status |
|---|---|---|---|---|---|
| c | green | 4 | 2 | 3 | no hierarchy edges |
| cpp | green | 7 | 4 | 3 | green |
| csharp | green | 13 | 5 | 3 | green |
| dart | green | 11 | 3 | 1 | green |
| go | green | 8 | 3 | 2 | no hierarchy edges |
| java | green | 11 | 3 | 1 | green |
| javascript | green | 7 | 2 | 1 | green |
| kotlin | green | 12 | 12 | 1 | green |
| objc | green | 16 | 10 | 1 | green |
| php | green | 19 | 12 | 4 | green |
| python | green | 7 | 5 | 4 | green |
| ruby | green | 7 | 18 | 2 | green |
| rust | green | 5 | 2 | 1 | no hierarchy edges |
| swift | green | 11 | 4 | 1 | green |
| typescript | green | 13 | 3 | 1 | green |

<!-- conformance:end -->

## Schema quick map

See [architecture.md](architecture.md#key-data-model-facts) for the table
inventory, and [above](#declared-types-routes-and-inferred-links) for
`type_facts`, `routes` and `inferred_links`. Indexes of note: `idx_edges_source/target/kind`,
`idx_symbols_name/qualified/file/kind`, `idx_imports_file/path/resolved`,
`idx_transitive_*`, and trigger-synced `symbols_fts`. `PRAGMA user_version` records the schema migration count;
individual applied migrations are tracked per key in `schema_meta`.
