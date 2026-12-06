# Code structure: cairn

Module map of the Rust engine and its entry points. Every path below was
read from the tree; re-verify with `rg --files rust/crates` before citing.

## Distribution
- One engine binary, `cairn`, built from `rust/crates/cairn-cli` and versioned
  by `Cargo.toml` `[workspace.package]`.
- Channels: PyPI bin wheels (`.github/workflows/release.yml`, installed with
  `uv` / `pipx` / `pip`), GitHub release tarballs
  (`.github/workflows/release-rust.yml`) installed directly, through
  `scripts/install.sh` or via `cargo binstall --git`, and `cargo install --git`.

## Cargo workspace (`rust/`)
| Crate | Role |
|---|---|
| `cairn-store` | SQLite schema mirror and migrations (`schema.rs`), connection factory (`conn.rs`), build lock and atomic swap (`swap.rs`), sqlite-vec helpers (`vec0.rs`), canonical dump (`dump.rs`) |
| `cairn-parse` | tree-sitter registry and per-language extraction (`parser_{script,web,apple,jvm,sys}.rs`), generic tier, symbol/edge/import model, rationale comments |
| `cairn-build` | scanner, rayon builder, resolver (exact/ambiguous/unresolved triage, repair), incremental update and watcher, transitive closure, dataflow, embeddings, routes and service calls, SCIP import and overlay (`scip/`) |
| `cairn-query` | read path and knowledge layer: search (FTS5 + vector + RRF), navigation and impact, flow and taint, federation, KM/memory/compass (`tools_km.rs`), wiki and task queue (`tools_wiki.rs`, `tasks.rs`), review engine, document ingestion (`convert.rs`, `ingest.rs`), skill generation |
| `cairn-daemon` | rmcp Streamable HTTP server for the 26 MCP tools (`server.rs`, `tools.rs`), bearer auth, healthz, daemon lifecycle (launchd plist on macOS, detached process elsewhere) |
| `cairn-cli` | the `cairn` binary: clap tree in `cli.rs` (Core / Knowledge / System groups dispatched to `cmds_*.rs`), agent install and hooks, doctor, dashboard (`dashboard/`, minijinja templates), pack |

Vendored: `rust/vendor/tree-sitter-dart` (workspace member) and
`rust/vendor/sqlite-vec` (patched crate).

## Entry points
- `rust/crates/cairn-cli/src/main.rs`: hidden gate and bench subcommands
  (`canonical-dump`, `build-graph`, `closure`; see `docs/cli-reference.md`),
  then `cli::run`.
- MCP: `cairn serve` (foreground) and `cairn connect` (ensures the shared
  daemon on loopback).
- Dashboard: `cairn dashboard`.

## Development tooling
- `rust/crates/xtask/`: repo gates, replay oracles, canonical-dump tooling
  and the measured gates (`cargo xtask` lists them), including the module
  drift gate (`cargo xtask module-map --check` over `docs/modules/`).
- `scripts/`: installers (`install.sh`, `uninstall.sh`), `g2_check.sh`,
  `ci-local.sh`, `wheel-smoke.sh`.
- `tests/fixtures/`: the per-language parser golden corpus (`golden/`) and
  the SCIP-indexing fixture repos (`scip-indexing/`).

## Tests and oracles
- Rust: unit tests in each crate, integration suites under
  `rust/crates/*/tests/`.
- Golden fixtures under `rust/golden/` (`mcp`, `cli`, `flow`, `nav`,
  `search`, `km`, `dump`, `embed`, `spike`, and pinned stores in `stores/`).

## Other trees
- `extensions/vscode/`: VS Code extension (npm-confined, separate release
  workflow).
- `docs/`: user and contributor documentation; `docs/cli-reference.md` is
  the CLI reference.
