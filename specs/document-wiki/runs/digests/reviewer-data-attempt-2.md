tools: Read, Grep, Glob, RespondToCoordinator
digest: lens data · BLOCK 0 · WARN 1 · NIT 0
F-data-01 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:750 · DATA-03 · The importer writes every passage vector with a bare autocommit INSERT OR REPLACE inside its batch loop, skipping the per-batch unchecked_transaction the repo's own embed pass wraps the same kind of writes in for the sibling table, so with the store opened WAL and no synchronous pragma set a full 2,000-passage import commits per row instead of per batch of 32 and pays SQLite's default fsync per commit on a table that grows.

## Evidence

### F-data-01

Repo root: /Users/tanle/Projects/cairn (paths below workspace-relative).

The new writer, one autocommit statement per vector, per batch of 32 backend results — rust/crates/cairn-query/src/tools_documents/import.rs:742-767:

```rust
for batch in to_embed.chunks(EMBED_BATCH) {
    let texts: Vec<String> = batch.iter().map(|passage| embedded_text(passage)).collect();
    let Ok((blobs, dim)) = embed_passages(env, &texts) else {
        break;
    };
    let stamped = iso_utc_now();
    for (offset, blob) in blobs.iter().enumerate() {
        let passage = batch[offset];
        let _ = conn.execute(
            "INSERT OR REPLACE INTO document_embeddings \
             (doc_id, passage_index, model, dim, vec, split_ver, embedded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
```

The repo's batched-transaction idiom for the same write shape on `knowledge_embeddings` — rust/crates/cairn-build/src/embeddings.rs:1023 and :1041:

```rust
let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
...
tx.commit().map_err(|e| e.to_string())?;
```

(the memory-vector reaper commits its deletes the same way, embeddings.rs:1241/1251). The import's connection is opened through `open_initialized` → `open_store`, which sets WAL without a synchronous pragma — rust/crates/cairn-store/src/schema.rs:524 (`conn.execute_batch("PRAGMA journal_mode = WAL; PRAGMA mmap_size = 268435456;")?;`, likewise conn.rs:54) — leaving SQLite's default synchronous=FULL in force, so each per-row commit above fsyncs the WAL. The table grows by contract: NFR-005 judges a 10,000-vector corpus, and the per-document cap is 2,000 passages (tools_documents.rs:10-12). The cost is write-path only — a failed or interrupted run leaves passages awaiting embedding, which the next import repairs — so WARN, not BLOCK.

### Verification notes (attempt 1 items and data inventory, in prose)

- Attempt 1's data WARN on the frozen dump golden is resolved: rust/golden/dump/self-corpus.norm.txt:4-5 now carries `[table document_embeddings]` with the column header `doc_id passage_index model dim vec split_ver embedded_at`, exactly the column order of schema.rs:215-222, the table block sitting empty (the self corpus holds no imported documents), so the re-record is consistent with the schema as written and `cargo xtask parity --store self` compares like against like.
- Attempt 1's ui finding about the reading view loading no app.js is fixed at the current tree: rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:40 now carries `{% block scripts %}<script src="{{ url_for('static', path='/app.js') }}?v={{ asset_version }}"></script>{% endblock %}`, so the matchMedia listener runs on wide loads.
- The known contract-internal tension (ux.md's literal "Wiki pages" heading versus spec NFR-010) stands with the owner per the panel; not re-reported here.
- Data inventory verified clean: the only production writes against `document_embeddings` are in rust/crates/cairn-query/src/tools_documents/import.rs (DELETE :508 before the page write, INSERT :751, reap DELETE :781, remove DELETE :810 — vectors first, file second, per contract D-005), all with bare table names; readers in search.rs:87/:107 and import.rs filter on `model` and `split_ver` and ignore rows whose page is gone; the swap carry list includes `("document_embeddings", "doc_id, passage_index, model, dim, vec, split_ver, embedded_at")` (rust/crates/cairn-store/src/swap.rs:53-55) with a seed row and per-table carry assertion (swap.rs:845-846, :868-870); the SCHEMA_SQL block matches tech.md's pinned SQL column for column and no migration marker was added, so existing stores gain the table idempotently on the next writable open with nothing dropped, locked, or backfilled; the frozen golden dump and docs/modules/modules.json (`query.documents` writes `["document_embeddings"]`, sole writer) agree with the schema; the golden CLI replay change is the one contracted help case (D-012).