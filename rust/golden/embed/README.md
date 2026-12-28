# Embeddings-build fixtures

- `corpus/` and `embed-corpus.kg` -- a small workspace and a store over it.
  `cargo test -p cairn-build --test embeddings_parity` builds a copy of both
  to show that a full index drops code vectors and keeps the knowledge side.
- `embed-golden.json` -- the result of embedding the symbols of that store
  (hash backend). Code has no vectors, so no test reads it.

Frozen: nothing regenerates these files.
