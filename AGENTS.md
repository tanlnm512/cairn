# cairn

Rust workspace (manifest at repo root, crates under `rust/`).

- Build: `cargo build --release --manifest-path Cargo.toml -p cairn-cli`
- Test: `cargo test --workspace --no-fail-fast`
- Gates: `cargo fmt --all -- --check`; `cargo clippy --workspace --all-targets -- -D warnings`
