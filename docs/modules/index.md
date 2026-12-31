# Modules — how cairn's engine is organized

← [Architecture](../architecture.md) · Generated map: [module-map.md](module-map.md)

Every engine source file under `rust/crates/cairn-{util,store,embed,parse,build,query,daemon,cli}/src`
belongs to exactly one module. The registry
([modules.json](modules.json)) names the modules, their files, flows,
surfaces, tables, allowed imports and tests; [module-map.md](module-map.md)
renders it; `cargo xtask module-map --check` fails CI when the code and the
registry drift. The debt still tolerated lives in
[baseline.json](baseline.json) and only shrinks.

## Reading the layering

- Commands are leaves. `cli.app` (the clap tree and display shell) imports
  every command module; commands import `cli.shared` and the engine crates,
  never each other and never `cli.app`.
- `query.graph` is the base of the query crate. Navigation, flow, repo,
  blast and search may point at it — never the reverse. The
  knowledge layer (`query.km` and its satellites) may reach across the query
  crate; nothing reaches back into it except `query.unified_search`,
  `query.entry_links`, `query.documents`, `query.ingest` and
  `query.skillgen`.
- `query.entry_links` computes, stores, reads and suggests the links of
  knowledge entries; `query.flow`, `query.ingest`, the CLI and the daemon
  import it.
- `query.unified_search` (`search.rs` and `search/`) sits on top of the
  query crate: it fuses the layer rankings of `query.search`, `query.km`,
  `query.documents` and `query.flow`, and only the CLI and the daemon import
  it.
- `cairn-build` flows parse → scan → graph → (resolver, scip, incremental,
  embed). Scan and util sit at the bottom; nothing below imports anything
  above. `build.derived` reads only the stored graph, so `build.graph` may
  call it.
- Each table has exactly one writing module (see the ownership table in
  [module-map.md](module-map.md)). Schema DDL in `store.schema` is exempt;
  the staged swap's database-to-database copies are not table writes.
- `cairn-util` and `cairn-embed` sit below both engines: `cairn-build` and
  `cairn-query` import them, and `cairn-build` never imports `cairn-query`.
  What the build needs from the query side arrives as a trait the CLI
  implements (`ConceptSource`, `ImpactSource`).
- `query.util` and `build.util` import nothing from their own crates — they
  are each crate's shared-helper floor.

## Triage recipe

1. Take the symptom (a failing command, tool or route) and name its flow
   (`F1`–`F9`, [docs/flows/index.md](../flows/index.md)).
2. Open [module-map.md](module-map.md), find the surface in the Surfaces
   column, and read along the row to the module, its files and its tests.
3. Run those tests first; `cargo test -p <crate>` keeps the loop short.
4. Changes to a module's imports: check the Allowed imports column — an edge
   the registry does not allow either becomes `may_import` (with a reason in
   the PR) or is debt the baseline refuses.

## Adding or moving a file

1. Register the file in the destination module in `modules.json` **before**
   creating or moving it — the gate fails on orphans and on paths that do
   not exist.
2. Create or move the file. Keep the destination module's `may_import`
   honest: if the file needs a new edge, extend the importing module's list,
   not the target's.
3. Run `cargo xtask module-map --check`. It fails on new debt, stale debt,
   import cycles, oversize files and a stale map; plain
   `cargo xtask module-map` regenerates the map.

## Directory modules

A large module is a directory module: the root file (`graph.rs`,
`tools_km.rs`, `ingest.rs` in `cairn-query`;
`cmds_core.rs`, `cmds_knowledge.rs`, `cmds_lifecycle.rs`, `cmds_doctor.rs`,
`agent_install.rs` in `cairn-cli`) keeps the `mod` declarations and `pub use`
re-exports, so call sites do not change, and the code lives in
`<name>/*.rs` next to it. The root and every file under `<name>/` belong to
the same module id; a new file there must be registered in `modules.json`
under that id before it is created. Name a file for its one behavior
(`tools_km/memory_capture.rs`, `ingest/pointers.rs`), not for the size it reached.

## Shrinking the baseline

The baseline is the split backlog: each entry is an illegal import edge, an
oversize file, or a table written by more than one module. Fix the debt in
code, run `cargo xtask module-map --update-baseline` — it rewrites the file,
refuses growth, and the check passes only when the tree and the baseline
agree. A PR that lands a fix must land the smaller baseline with it.

## Follow-up phases, in evidence order

1. **Build pipeline.** Extract `build.persist` as the single writer of the
   graph tables, breaking the `builder ↔ incremental ↔ scip` cycle. Add
   `cairn-embed` and `cairn-util`, and remove the `cairn-build` →
   `cairn-query` dependency (the inverted layer: the embedder, the OKF
   types, the structural-edges constant and the JSON helper).
2. **Daemon and agents.** Split `lifecycle.rs`. Move the shell helpers
   commands reach for (display, paths) into `cli.shared`, which breaks the
   command-module cycle.
3. **Knowledge and memory.** Break the query cycles.
4. **CLI and dashboard.** Split `dashboard/mod.rs`; point the dashboard at
   query functions instead of its own SQL.
5. **Parsers and blast.** Split `parser_script.rs`, `parser_sys.rs` and
   `blast.rs`, the remaining oversize files in the baseline.

Each phase exits when the baseline is smaller, `cargo test --workspace` is
green and the parity suites pass.
