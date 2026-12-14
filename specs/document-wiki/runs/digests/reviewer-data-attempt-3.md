tools: Glob, Grep, Read, RespondToCoordinator
digest: lens data · BLOCK 1 · WARN 1 · NIT 0
F-data-01 · BLOCK · rust/crates/cairn-query/src/tools_documents/import.rs:779 · DATA-01 · The import reaps any `doc_id` absent from `bundle.list_concepts`, which silently returns an empty or partial listing when the bundle root fails to canonicalize or a directory cannot be read, so one unreadable subtree makes every import silently delete the stored vectors of pages that still exist, where the pinned model reads absence per file and keeps unreadable concepts.
F-data-02 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:750 · DATA-03 · Every passage vector is inserted by its own autocommit statement with the insert error swallowed while the passage is still counted embedded, skipping the repository's one-transaction-per-batch idiom that both cited models use, so a large document pays up to 2,000 implicit transactions on the table the contract sizes at 10,000 vectors and an outcome line can report passages as embedded that the store never held.

## Evidence

### F-data-01
File: /Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs

The reaper's absence set is a directory listing, taken at import.rs:183-188 and applied at import.rs:778-787:

```rust
let live: HashSet<String> = bundle
    .list_concepts(Some(DOCUMENT_PAGES_PREFIX))
    .into_iter()
    .collect();
reap_orphan_vectors(conn, &live);
...
    for doc_id in rows.flatten().collect::<Vec<_>>() {
        if !live.contains(&doc_id)
            && let Err(e) = conn.execute(
                "DELETE FROM document_embeddings WHERE doc_id = ?1",
                rusqlite::params![&doc_id],
            )
            {
                eprintln!("cairn: document vector reaping failed: {e}");
            }
    }
```

The listing it trusts degrades silently, /Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_km/bundle.rs:83-90:

```rust
let Ok(root) = self.root.canonicalize() else {
    return ids;
};
let mut stack = vec![root.clone()];
while let Some(dir) = stack.pop() {
    let Ok(entries) = std::fs::read_dir(&dir) else {
        continue;
    };
```

A failed canonicalize returns an empty `ids` (line 84); a failed `read_dir` on any subdirectory drops that whole subtree (line 89). Every page under it then reads as absent and its vector rows are deleted — the deletes succeed, so nothing is even logged. Rows at risk: the `document_embeddings` rows of pages inside any unreadable subtree (or all rows, if the bundle root is transiently unreadable), while the page files stand.

The contract pins a different model. /Users/tanle/Projects/cairn/specs/document-wiki/tech.md, Solution, import step 10: "Reap: delete vectors whose `doc_id` has no page file, the way `reap_orphaned_memory_embeddings` does (`rust/crates/cairn-build/src/embeddings.rs:1212`)." That model never derives absence from a listing — /Users/tanle/Projects/cairn/rust/crates/cairn-build/src/embeddings.rs:1229-1236:

```rust
for cid in &doc_ids {
    // Only a missing file reads as absent; unreadable concepts are kept.
    let Ok(path) = bundle.concept_file(cid) else {
        continue;
    };
    if !path.exists() {
        orphaned.push(cid.clone());
    }
}
```

Under the pinned criterion an unreadable bundle reads as "kept"; under the implemented one it reads as "delete everything". The implemented deletes are also per-doc autocommit, while the pinned model commits its deletes in one transaction (embeddings.rs:1241).

### F-data-02
File: /Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs

`embed_and_store` batches only the backend request; the store writes are per-row autocommit with errors discarded, import.rs:742-766:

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
            rusqlite::params![
                page_id,
                passage.index as i64,
                &env.model,
                dim as i64,
                blob,
                SPLIT_VER,
                stamped
            ],
        );
    }
    embedded += blobs.len();
}
```

A failed insert is dropped on the floor and `embedded += blobs.len()` still counts the passage as embedded for the outcome line and the closing `Embedded N passage(s).` line.

The repository idiom for exactly this write commits each batch in one transaction, /Users/tanle/Projects/cairn/rust/crates/cairn-build/src/embeddings.rs:1023-1041 (`embed_knowledge`, the model tech.md step 9 cites):

```rust
let tx = conn.unchecked_transaction().map_err(|e| e.to_string())?;
for ((cid, chunk), blob) in batch.iter().zip(&blobs) {
    ...
    tx.execute(
        "INSERT INTO knowledge_embeddings \
         (doc_id, chunk_index, model, dim, vec, chunk, embedded_at) \
         VALUES (?, 0, ?, ?, ?, ?, ?) \
         ON CONFLICT(doc_id, chunk_index, model) DO UPDATE SET \
         dim=excluded.dim, vec=excluded.vec, chunk=excluded.chunk, \
         embedded_at=excluded.embedded_at",
        rusqlite::params![cid, env.model, dim, blob, chunk, now],
    )
    .map_err(|e| e.to_string())?;
    embedded += 1;
}
tx.commit().map_err(|e| e.to_string())?;
```

The memory reaper wraps its deletes the same way (embeddings.rs:1241). Scale context: /Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents.rs:12 `pub const PASSAGES_MAX: usize = 2_000;` per document, and the contract sizes the table at 10,000 passage vectors (spec.md NFR-005), so one initial import of a few large documents issues thousands of single-row implicit transactions where the idiom issues one per batch of 32.