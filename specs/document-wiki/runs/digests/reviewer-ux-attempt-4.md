tools: Read, Glob, Grep

digest: lens ux · BLOCK 0 · WARN 2 · NIT 0

F-ux-01 · WARN · rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:49 · UX-07 · A `--dry-run` with a working embedding backend prints `, 0 embedded` in every `would create`/`would update` detail even though the same preview projects the redaction count, so the line ux.md draws as "what would happen" misstates the embedding outcome the real run produces and can read as a missing backend.
F-ux-02 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:261 · UX-04 · A subdirectory whose listing fails is silently dropped from a directory import — no outcome line names it, the closing counts exclude it, and the command still exits 0, so the user cannot learn the import was partial, against NFR-007's promise that a file that cannot be read is reported with its reason.

## Evidence

### F-ux-01

`rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:40-49` — the Created/Updated detail always appends the embedded count from `outcome.embedded`:

```rust
detail.push_str(&format!(", {} passage(s)", outcome.passages));
if outcome.not_indexed > 0 {
    detail.push_str(&format!(", {} not indexed", outcome.not_indexed));
}
detail.push_str(&format!(", {} embedded", outcome.embedded));
```

`rust/crates/cairn-query/src/tools_documents/import.rs:492-500` — in the dry run (no store connection) every projected field is set except the embedding count, which stays at the `FileOutcome::blank()` default of 0, while the redaction count on the same line *is* projected:

```rust
let Some(conn) = conn else {
    count_imported(report, kind, redactions);
    outcome.kind = kind;
    outcome.page_id = Some(action);
    outcome.passages = split.passages.len();
    outcome.not_indexed = split.not_indexed;
    outcome.redactions = redactions;
    outcome.as_written = !request.redact;
    return (outcome, None);
};
```

A real import of the same file with a backend available embeds every kept passage (`import.rs:538-539`, `embed_and_store` over all `split.passages`), so `cairn wiki import docs --dry-run` prints `would create  a.md  page wiki/documents/a, 3 passage(s), 0 embedded` where the run it previews prints `3 embedded`; no closing line or warning corrects the number (the dry-run closing lines at `wiki_documents.rs:100-118` carry no embedding line, and the backend warning is suppressed because the backend is available). The contract clause, ux.md "Preview an import" step 2: "The command prints the same lines with each outcome worded as what would happen, the redaction each file would get included, so the user sees what would be redacted." — the `{e}` slot of the shared outcome-line format (ux.md Copy: `created  {file}  page {id}, {n} passage(s), {e} embedded`) is the one part of that "what would happen" the preview does not project, on lines whose redaction slot is projected.

### F-ux-02

`rust/crates/cairn-query/src/tools_documents/import.rs:260-263` — an unreadable subdirectory contributes no entries and no report:

```rust
fn walk_dir(dir: &Path, root: &Path, out: &mut Vec<Entry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
```

User situation: `cairn wiki import ~/notes` where one subfolder denies listing (the codebase's own reaper test at `import.rs:926-932` creates exactly this with mode `0o300`). Every document under that folder is absent from the report — no `skipped` line with a reason, no `failed` line — while the files beside it import, the closing line counts only what was seen, and the run exits 0. The walk failure leaves no retry or escape path and nothing on stderr: it is a silently swallowed failure of a user-triggerable state. The contract clauses: spec.md NFR-007, "A file that cannot be read or converted shall not stop an import or a search: the import shall report it with its reason and continue with the remaining files."; ux.md "Import documents" step 3, "A skipped file carries its reason and does not stop the run." — here the files cannot even be looked at, and nothing tells the user why their documents are missing from the wiki. (The same silent path exists for the root in `list_entries`, but there the empty result falls through to `Error: no document could be imported from {path}.` and exit 1 at `import.rs:195-197`, so only a nested directory is silent.)