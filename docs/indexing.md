# Indexing: how code gets into the graph

← [README](../README.md)

Read this when you're touching the build path, the resolver, or wondering
what `cairn build` / `cairn update` actually do. The engine lives in the
`cairn-build` crate (scanner, builder, resolver, incremental) with
per-language extraction in `cairn-parse`.

![The full build pipeline: the build lock, scan, staging store, parse, insert, resolve and derive stages, then the swap that publishes the staging store](diagrams/build-pipeline.svg)

## Full build (`cairn build` / `cairn init`)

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
   imports/embeddings; incoming cross-repo edges are nulled to
   `unresolved`. Crash recovery: `repo_build_state` marks an in-progress
   rebuild and is cleared only on completion. A full build skips the clear
   entirely — it fills a fresh staged store.

4. **Parse** — `cairn-parse` on a rayon pool (`CAIRN_WORKERS`, default cpu
   count, clamped 1–256); scan order is restored with a stable sort before
   any insert, so output is independent of parse completion order. 15
   languages: python, typescript, javascript, java, kotlin, swift, go, dart,
   csharp, c, cpp, objc, php, ruby, rust. Each parser returns a `ParsedFile`
   (symbols, edges, imports).

5. **Insert** — write `files`, `symbols` (`source='tree_sitter'`),
   `imports`, `edges` (unresolved at this point), `rationale`.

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

7. **Derived indexes** — `cairn build --with-closure` materializes
   `transitive_edges` (multi-hop calls at O(1), keyed
   `(source_id, target_id, distance)`); the precomputed impact
   index is a separate step, `cairn dataflow build` (capped by
   `--max-symbols` / `CAIRN_DATAFLOW_MAX_SYMBOLS`, default 2000).

8. **Persist** — a full build always writes into a fresh staged store
   (`<db>.tmp`) and atomically swaps it in under the build lock, carrying
   the telemetry tables across; `--staging` only adds the before-swap hook
   (empty-build refusal, closure with `--with-closure`, checkpoint) and
   cannot be combined with `--repo`. A `build_runs` row records timings
   and resolution stats.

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
  snapshot old symbol names, delete the file's rows (edges, embeddings +
  ANN vec0 entries, imports, symbols, rationale), re-parse and re-insert if
  the file still exists.
- **After**: the resolver re-runs per repo; `repair_incoming_edges`
  re-resolves edges in *other* files that pointed at deleted or renamed
  symbols — unique to the incremental path — and cross-repo `imports` edges
  nulled by the delete leg are re-materialized.
- **Embeddings after `update`**: the reindex deletes the changed files'
  embedding rows. When a non-hash embed backend is configured, `update`
  (and `update --file`) re-embeds the affected symbols immediately; with the
  hash backend the dropped rows are reported as an embed debt — the update
  summary and `cairn doctor` show "N symbol(s) awaiting embed — run
  `cairn embed`" (the debt is recorded as an `embed_debt` event so a fully
  dropped index stays visible).
- **What survives a full build**: the staged swap carries the telemetry
  tables and the embeddings. Vectors are matched by their stable identity
  (repo, file path, file hash, qualified name, line, model) onto the rebuilt
  symbols — an unchanged workspace rebuilds with its whole embedding index
  intact and re-embeds nothing; `memory_embeddings` carries wholesale; the
  vec0 ANN mirrors are rowid-bound and rebuild on the next embed pass.

## What agents should know about resolution labels

Precise queries (`get_callers`, `impact_analysis` default) follow only
`exact` edges — ground truth for blast radius. **Empty precise ≠ unused**:
retry `fuzzy=true` before concluding a symbol is dead; fuzzy results are a
candidate list to verify, not truth. Kotlin `operator fun invoke` idioms are
handled (bare and explicit-receiver call shapes retarget correctly).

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
| rust | green | 5 | 2 | 0 | no import edges; no hierarchy edges |
| swift | green | 11 | 4 | 1 | green |
| typescript | green | 13 | 3 | 1 | green |

<!-- conformance:end -->

## Schema quick map

See [architecture.md](architecture.md#key-data-model-facts) for the table
inventory. Indexes of note: `idx_edges_source/target/kind`,
`idx_symbols_name/qualified/file/kind`, `idx_transitive_*`, and trigger-synced
`symbols_fts`. `PRAGMA user_version` records the schema migration count;
individual applied migrations are tracked per key in `schema_meta`.
