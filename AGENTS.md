# cairn

Rust workspace (manifest at repo root, crates under `rust/`).

- Build: `cargo build --release --manifest-path Cargo.toml -p cairn-cli`
- Test: `cargo test --workspace --no-fail-fast`
- Gates: `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings`
- Quality ratchets (docs/flows/skills/module map): `make gates`; frozen-oracle replays: `cargo xtask parity --store self && cargo xtask cli-golden`
