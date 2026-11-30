# Nav fixtures

- `nav-store.kg` — the cairn self-store corpus, pruned to the tables the four nav
  tools read (`repos`, `files`, `symbols`, `edges`, `imports`; no FTS, no
  embeddings, no closure) and verified response-equal to the full store for
  the four nav-tool golden queries before check-in.

- `../mcp/{find_definition,get_callers,get_callees,impact_analysis}.json` —
  the committed goldens the Rust nav port must reproduce.

Frozen: the bytes are the spec of record; nothing regenerates them.
Verify with `cargo test -p cairn-query --test nav_golden`, which reads only
these checked-in bytes.
