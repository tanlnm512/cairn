# cairn — rust workspace

Seven crates (`cairn-store`, `cairn-query`, `cairn-parse`, `cairn-build`,
`cairn-daemon`, `cairn-cli`, `xtask`) plus the vendored `tree-sitter-dart`
and `sqlite-vec` crates build the `cairn` engine binary that every install
channel ships. The workspace version is bumped at release time; cut the
`v*` tag from a tree whose workspace version already equals it.

- Frozen contracts: the `.kg` schema and the 24-tool MCP surface, pinned by
  the goldens under `golden/`
- Oracle replay: `cargo xtask` (canonical dump/diff, parity runner, cli
  goldens) plus `scripts/g2_check.sh` (g2 dump-parity check)
- Gates: `cargo fmt --all -- --check`, `cargo clippy --workspace --all-targets
  -- -D warnings`, `cargo test --workspace` (CI leg `.github/workflows/rust.yml`).
  Opt-in native-embed tests run with `CAIRN_EMBED_TEST_NATIVE=1 cargo test -p
  cairn-query --features local-embed --test native_embed` after
  `cairn embed --download-model` warms the model cache.
- Directory modules: a root file such as `cmds_core.rs` or `tools_km.rs` holds
  only `mod` declarations and `pub use`; the code lives in `<name>/*.rs`, and a
  new file there must be registered in `docs/modules/modules.json` under the
  same module id (`docs/modules/index.md`).
- Module drift gate: `cargo xtask module-map --check` (ci.yml quality-ratchet)
  fails on registry drift — orphans, imports outside `docs/modules/modules.json`,
  new or stale baseline debt, cycles, a stale map.
- Dependencies: exact `=` pins for the storage/server/parsing crates (the
  kotlin grammar by git rev), caret ranges for tokio, axum, serde,
  serde_json, regex; all gated by cargo-deny
