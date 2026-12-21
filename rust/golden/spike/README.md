# Spike fixtures

- `search-store.kg` — the cairn self-store corpus, capped to an evenly spaced
  sample of indexable files, pruned to the tables the keyword symbol ranking
  reads (`repos`, `files`, `symbols`, `symbols_fts`). The serve boot-guard
  and daemon healthz tests read it.
- `../search/symbol_rankings.json` — the frozen ranking oracle for the spike
  queries; it replays over `../stores/self/store.kg`, not this store.

Frozen: the bytes are the spec of record; nothing regenerates them.
Verify the oracle with `cargo test -p cairn-query --test golden_search`.
