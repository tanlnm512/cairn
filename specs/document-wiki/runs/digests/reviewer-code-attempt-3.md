tools: Read, Glob, Grep

digest: lens code · BLOCK 0 · WARN 1 · NIT 2

F-code-01 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:750 · CODE-03 · A failed passage-vector INSERT is discarded with `let _` while the batch still counts toward `embedded`, so a store write that fails (disk full, busy database) is reported on the outcome line and the closing "Embedded {e} passage(s)." line as embedded even though the passage has no vector.
F-code-02 · NIT · rust/crates/cairn-query/src/tools_documents/read.rs:168 · CODE-02 · A heading whose first character is exactly the 16,001st is dropped from the cut notice's continuation list, because `entry.line > cut_line` cannot distinguish a cut at the heading's line start from a cut mid-line, so `wiki_read` says no further section begins after the cut when one begins at the cut.
F-code-03 · NIT · rust/crates/cairn-query/src/tools_documents/split.rs:237 · CODE-02 · The region-pieces doc comment promises that joining the pieces with `\n` gives the region text back, but a mid-line cut makes that join insert a newline the original lacks, so the stated roundtrip invariant only holds for plain concatenation.

## Evidence

### F-code-01
`/Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs:744-765`:

```rust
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
                rusqlite::params![...],
            );
        }
        embedded += blobs.len();
```

The function's own doc comment (line 731) covers only a batch-transport failure ("a backend failure leaves the remaining passages awaiting embedding"); a per-row INSERT failure is swallowed and the row still counted: `embedded += blobs.len()` runs after the loop over `blobs` regardless of any execute result. The caller (`process_file`) puts this count on the outcome line (`outcome.embedded = embedded`, line 546/480) and the closing aggregate (`report.embedded += embedded`, line 541), while the run's awaiting count is recomputed from the table (`count_stored_vectors`, line 190) — so the closing lines can state "N embedded" beside a nonzero awaiting count for passages the same run claimed to have embedded. Reachable on any SQLite write error (disk full, locked database); FR-003's outcome line and FR-009's "store every vector with its passage" are what the line misreports. Self-repaired only by a later import's backfill (FR-025).

### F-code-02
`/Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/read.rs:159-170`:

```rust
pub fn cap_read(page_id: &str, text: &str) -> (String, Option<String>) {
    let cut = match text.char_indices().nth(READ_MAX_CHARS) {
        Some((byte, _)) => byte,
        None => return (text.to_string(), None),
    };
    let cut_line = text[..cut].matches('\n').count();
    let after: Vec<String> = split_passages(text)
        .toc
        .into_iter()
        .filter(|entry| entry.line > cut_line && !entry.path.is_empty())
```

Trigger: a page whose first 16,000 characters end exactly at a newline, with a heading as the next line (e.g. `## Early` + 15,990 characters + `\n` + `## Late\nlate body\n`). Then `cut_line` equals the heading's own 0-based line index, `entry.line > cut_line` is false, `after` is empty, and the notice (lines 171-175) reads "No further section begins after the cut — read the whole page with: cairn wiki show …" even though that section begins with the very next character after the cut — ux.md pins "Continue with section=\"{heading path}\"" for sections that begin after the cut, and the notice's terminal sentence is reserved for the case D-011 defines as none beginning after it.

### F-code-03
`/Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/split.rs:235-237`:

```rust
/// The passage pieces of one region: blank-edge lines dropped, a piece longer
/// than [`PASSAGE_MAX_CHARS`] cut into consecutive pieces at line boundaries
/// or mid-line; joining the pieces with `\n` gives the region text back.
```

The mid-line cut the same comment allows is built at lines 252-265 (segments of one line split at `PASSAGE_MAX_CHARS` chars, pushed with no separator into `current`), so a 4,096-character single line yields two pieces whose `"\n"`-join is `2048 chars + "\n" + 2048 chars` while the region text has no newline at that position — the property that actually holds is concatenation without a separator, and a roundtrip assertion written from this comment contradicts the code. The splitter's own test (`a_long_passage_is_cut_without_loss_or_repetition`, lines 320-340) asserts only piece lengths and line spans, not the join.