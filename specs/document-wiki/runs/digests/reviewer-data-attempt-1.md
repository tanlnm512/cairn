tools: Glob, Grep, Read, RespondToCoordinator
digest: lens data · BLOCK 0 · WARN 1 · NIT 1
F-data-01 · WARN · rust/crates/cairn-store/src/schema.rs:214 · DATA-05 · The new `document_embeddings` table is a Content table the canonical dump exports, but the frozen store contract rust/golden/dump/self-corpus.norm.txt (not in the change set) has no such section and kg-normalize drops only build_runs, events, tool_metrics and dataflow, so every fresh store's dump now differs from the frozen reference and the G2 base gate fails, leaving the schema and its pinned dump contract disagreeing.
F-data-02 · NIT · rust/crates/cairn-query/src/tools_documents/import.rs:750 · DATA-06 · A failed INSERT OR REPLACE into document_embeddings is swallowed while `embedded` still adds `blobs.len()`, so the per-file detail and the closing Embedded line can claim vectors the store does not hold until the store-derived awaiting recount prints the truth.

## Evidence

### F-data-01

The schema gains the table (additive DDL, no migration marker), /Users/tanle/Projects/cairn/rust/crates/cairn-store/src/schema.rs:214-224:

```sql
CREATE TABLE IF NOT EXISTS document_embeddings (
    doc_id TEXT NOT NULL,
    passage_index INTEGER NOT NULL,
    ...
    PRIMARY KEY (doc_id, passage_index, model)
);
CREATE INDEX IF NOT EXISTS idx_document_embeddings_model ON document_embeddings(model);
```

The dump exports every Content table, even empty ones, /Users/tanle/Projects/cairn/rust/crates/cairn-store/src/dump.rs:144-163 (`document_embeddings` classifies Content at dump.rs:102-103):

```rust
let mut tables: Vec<&String> = classes
    .iter()
    .filter(|(_, class)| **class == TableClass::Content)
    ...
    lines.push(format!("[table {table}]"));
    lines.push(format!("# columns: {}", ...));
```

Precedent: the frozen dump holds empty sections, e.g. /Users/tanle/Projects/cairn/rust/golden/dump/self-corpus.norm.txt:15953-15954:

```
[table memory_embeddings]
# columns: doc_id	chunk_index	model	dim	vec	chunk	embedded_at
```

and a grep of `^\[table ` over that file lists no `[table document_embeddings]`. The file is absent from /Users/tanle/Projects/cairn/specs/document-wiki/runs/review/paths.txt, so it was not re-recorded. Normalization would not remove the new section, /Users/tanle/Projects/cairn/rust/crates/xtask/src/kg_normalize.rs:7:

```rust
const DROP_TABLES: &[&str] = &["build_runs", "events", "tool_metrics", "dataflow"];
```

The G2 gate requires the fresh dump to match the frozen one, /Users/tanle/Projects/cairn/scripts/g2_check.sh:113-121:

```bash
dump_normalized "$WORK/rs.kg" rs "$WORK/corpus" || ...
xtask kg-diff "$FROZEN_NORM" "$WORK/rs.norm"
...
echo "G2 base: FAIL — canonical dump differs from the frozen reference (kg-diff exit $diff)"
```

and `kg-diff` reports a one-sided table as a difference, /Users/tanle/Projects/cairn/rust/crates/xtask/src/kg_diff.rs:127-130:

```rust
for name in names_b.difference(&names_a) {
    diffs += 1;
    report.push(format!("only in B: [table {name}]"));
}
```

The fresh store is built through the schema, /Users/tanle/Projects/cairn/rust/crates/cairn-build/src/builder.rs:269-272 (`open_initialized` applies `SCHEMA_SQL`), so the built corpus store carries the table and its dump section. Contract note: tech.md's code guide area 1 and area 8 never name the dump golden (area 8 re-records only the `wiki --help` CLI case, D-012), so the change follows the contract as written while the repo's own store gate (schema.rs:8 calls the golden dump "the store contract") breaks. No stored rows are at risk; this is schema-contract drift, hence WARN.

### F-data-02

The batch writer swallows insert failures but counts every blob as embedded, /Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs:744-767:

```rust
let Ok((blobs, dim)) = embed_passages(env, &texts) else {
    break;
};
...
for (offset, blob) in blobs.iter().enumerate() {
    let passage = batch[offset];
    let _ = conn.execute(
        "INSERT OR REPLACE INTO document_embeddings \
         (doc_id, passage_index, model, dim, vec, split_ver, embedded_at) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        ...
    );
}
embedded += blobs.len();
```

`outcome.embedded = embedded` feeds the per-file line (wiki_documents.rs:49 `detail.push_str(&format!(", {} embedded", outcome.embedded))`) and `report.embedded` the closing line (wiki_documents.rs:139). The mitigating control is the store-derived recount at import.rs:189-192 (`count_stored_vectors`, import.rs:719-728), which makes the awaiting line exact, so the loss surfaces as awaiting rather than as corruption; hence NIT.