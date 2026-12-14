tools: Read, Grep, Glob, RespondToCoordinator
digest: lens code · BLOCK 0 · WARN 2 · NIT 3
F-code-01 · WARN · rust/crates/cairn-cli/src/dashboard/documents.rs:96 · CODE-01 · The dashboard renders the raw stored format value ("md", "pdf", "docx") as the format label and prefixes the reading-view provenance with "Source:", where ux.md pins the labels Markdown, PDF and Word and a provenance line beginning "Imported from" — the daemon maps the same values through `format_label` but the dashboard context and templates do not.
F-code-02 · WARN · rust/crates/cairn-cli/src/dashboard/documents.rs:205 · CODE-01 · The reading view's not-found and unreadable bodies drop ux.md's exact way-out sentence ("Import the file again with `cairn wiki import PATH`") and the unreadable page alters the pinned wording around the reason, contradicting the exact-string contract and ux.md's rule that every error says what failed and the way out.
F-code-03 · NIT · rust/crates/cairn-query/src/tools_documents/import.rs:750 · CODE-03 · `embed_and_store` ignores each row's INSERT result and then adds the whole batch to the embedded count, so a failed insert is reported as embedded (the run's awaiting line stays truthful because it recounts rows afterwards, but the per-file and closing embedded counts overstate).
F-code-04 · NIT · rust/crates/cairn-query/src/tools_documents/split.rs:237 · CODE-02 · The `region_pieces` doc comment claims joining the pieces with a newline reconstructs the region text, which is false when one long line was cut at the 2,048th character (the two pieces must be concatenated directly); FR-008's no-loss rule itself holds.
F-code-05 · NIT · rust/crates/cairn-query/src/tools_documents/import.rs:265 · CODE-03 · `walk_dir` silently returns when a subdirectory cannot be listed, so every document under it is neither imported nor reported and the run still exits 0, with no skipped line or warning naming the directory.

## Evidence

### F-code-01
ux.md (Reading view, lines 463-468): "Provenance line: \"Imported from {path} · {format} · {n} passages\"." and "Format labels: \"Markdown\", \"PDF\", \"Word\"."; the catalog's Source column shows "the file's path under the imported folder, with a format label". The code:
`rust/crates/cairn-cli/src/dashboard/documents.rs:93-97`
```rust
            "source": concept
                .ext_str("doc_rel")
                .unwrap_or_else(|| concept.ext_str("doc_source").unwrap_or_default()),
            "format": concept.ext_str("doc_format").unwrap_or("markdown"),
```
`rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:13`
```html
    Source: <code>{{ page.source }}</code> · {{ page.format }} ·
```
`rust/crates/cairn-cli/dashboard-assets/templates/wiki_documents.html:40`
```html
      <td><code>{{ d.source }}</code> <span class="doc-format">{{ d.format }}</span></td>
```
The importer stores the raw lowercased extension (`import.rs:523` `("doc_format".to_string(), ys(&suffix[1..]))`, i.e. "md"/"pdf"/"docx"). The daemon does map it — `rust/crates/cairn-daemon/src/tools.rs:1163-1170` `fn format_label(format: &str) -> &str { match format { "md" | "markdown" => "Markdown", "pdf" => "PDF", "docx" => "Word", ... } }` — but `documents.rs` performs no such mapping, so the two dashboard surfaces show "md" where the contract pins "Markdown", and the provenance line reads "Source:" where ux.md pins "Imported from". A dashboard test even freezes the raw value (`wiki_documents_dashboard.rs:579` `body.contains("Source: <code>") && body.contains(" · md ·")`).

### F-code-02
ux.md lines 469-470: Not found — text "No imported document exists at this id. Import the file again with `cairn wiki import PATH`."; Unreadable — "The page file could not be read ({reason}). Import its source file again with `cairn wiki import PATH`." The code:
`rust/crates/cairn-cli/src/dashboard/documents.rs:201-208`
```rust
        Err(_) => {
            return not_found_page(
                StatusCode::NOT_FOUND,
                "Document not found",
                "No imported document exists at this id.",
                "/wiki",
                "Back to the wiki",
            );
        }
```
`rust/crates/cairn-cli/src/dashboard/documents.rs:248-258`
```rust
fn unreadable_page(reason: &str) -> Response {
    not_found_page(
        StatusCode::INTERNAL_SERVER_ERROR,
        "This document page cannot be read",
        &format!(
            "The page file could not be read: {}.",
            html_escape(reason, false)
        ),
```
Both bodies end at the failure statement; the pinned command-to-run sentence is absent, and the unreadable wording uses "could not be read: {reason}." where ux.md pins "could not be read ({reason})". `wiki_documents_dashboard.rs:620-634` asserts the truncated strings, so the tests pin the deviation rather than the contract.

### F-code-03
`rust/crates/cairn-query/src/tools_documents/import.rs:748-766`
```rust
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
The insert result is discarded and the batch size is counted regardless, so a row that failed to store is reported in `{e} embedded` (outcome line and `Embedded {e} passage(s).` closing line). The awaiting count is unaffected (`import_documents` recounts with `count_stored_vectors`, lines 189-192), so the two closing numbers can disagree on this path.

### F-code-04
`rust/crates/cairn-query/src/tools_documents/split.rs:235-237`
```rust
/// The passage pieces of one region: blank-edge lines dropped, a piece longer
/// than [`PASSAGE_MAX_CHARS`] cut into consecutive pieces at line boundaries
/// or mid-line; joining the pieces with `\n` gives the region text back.
```
For a single line longer than 2,048 characters the line is segmented mid-line (lines 255-265) and the second segment starts a fresh piece with no separator (lines 277-284: after the flush, `current.is_empty()` so no `\n` is pushed). The pieces concatenate directly to the original; joining them with `\n` inserts a newline the source does not contain. The behavior satisfies FR-008 ("without losing or repeating text") and tech.md's "concatenating the pieces gives back the passage exactly"; only the comment's stated invariant is wrong.

### F-code-05
`rust/crates/cairn-query/src/tools_documents/import.rs:264-267`
```rust
fn walk_dir(dir: &Path, root: &Path, out: &mut Vec<Entry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
```
A subdirectory whose `read_dir` fails contributes no entries and no line, unlike every other unreachable file, which is reported `skipped` with a reason (D-013, FR-003, NFR-007); the run then exits 0 with those documents silently absent from both the import and the report. A top-level read failure is handled (it yields the exit-1 "no document could be imported" path), only nested directories are silent.

Not verified: the diff file `specs/document-wiki/runs/review/diff.patch` itself was unreadable to my tools — it embeds the untracked binary fixtures (`tests/fixtures/convert/*.pdf`, `*.docx`), so both Read and Grep reject it as binary. I reviewed the working-tree state of all 74 changed paths against spec.md, tech.md, ux.md and tests.md instead; which lines of the modified files are new versus pre-existing (the exact hunks) is therefore not verified. The binary fixtures were not read. No tests, linters or gates were run (read-only role), so test pass/fail and the byte-for-byte stability of `render_markdown_with_toc` (asserted by the existing `dashboard_parity` regression suite, TC-101) are unobserved. Docs in the paths list I did not open: README.md and rust/README.md beyond the tool-count greps (both now say 26), docs/architecture-diagrams.md, docs/diagrams/*, docs/flows/* (coverage regeneration not verified), docs/modules/module-map.md, brainstorms/*, and `rust/crates/cairn-daemon/src/server.rs` beyond the routing-line grep.