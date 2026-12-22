# cairn

Rust workspace (manifest at repo root, crates under `rust/`).

- Build: `cargo build --release --manifest-path Cargo.toml -p cairn-cli`
- Test: `cargo test --workspace --no-fail-fast`
- Gates: `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings`
- Quality ratchets (docs/flows/skills/module map): `make gates`; frozen-oracle replays: `cargo xtask parity --store self && cargo xtask cli-golden`
- Build storage: while iterating, test only the crate you changed (`cargo test -p <crate>`) and run the full workspace once before a PR; never create extra target dirs; run `make clean-stale` when `rust/target` exceeds 10 GB and no build is running
