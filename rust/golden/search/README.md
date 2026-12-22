# Search fixtures

- `symbol_rankings.json` -- the ranking oracle of the retained symbol
  pipeline, converted once from the captured spike query / response pairs
  into ranked rows; it replays over `../stores/self/store.kg`, the store the
  captures pinned.
  - `keyword` -- per pattern, the total row count at limit 100 and the
    first 50 rows (`kind`, `name`, `file`, `line`, `repo`), compared as a
    set because the capture compared sorted lines.
  - `hybrid` -- per query, the ordered matches (`provenance`, `score` at
    two decimals, `kind`, display name, file basename, `repo`, first chunk
    line) and `dense_error`, under the pinned hash backend with rerank off.
- `semantic-store.kg` -- the cairn self-store corpus, capped to an
  evenly spaced sample of indexable files, built and hash-embedded,
  pruned to the tables the hybrid symbol ranking reads
  (`repos`, `files`, `symbols`, `symbols_fts*`, `embeddings`); no test
  replays the oracle over it.

Frozen: the bytes are the spec of record; nothing regenerates them, and the
oracle is never re-captured from Rust output.
Verify with `cargo test -p cairn-query --test golden_search`, which reads only
these checked-in bytes.
