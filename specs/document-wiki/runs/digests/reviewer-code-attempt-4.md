tools: Glob, Grep, Read, RespondToCoordinator

digest: lens code · BLOCK 0 · WARN 1 · NIT 0

F-code-01 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:261 · CODE-03 · A subdirectory whose listing fails (read_dir error) is silently dropped by the walker, so every document under it gets no outcome line, no skip count and no report while the run still closes with complete-looking counts and exit 0, violating the pinned rule that every non-hidden entry gets a line and an unreadable file is reported with its reason.

## Evidence

### F-code-01

The walker swallows the `read_dir` failure and returns without any entry or report — `/Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs:260-263`:

```rust
fn walk_dir(dir: &Path, root: &Path, out: &mut Vec<Entry>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
```

Reachability is proven by the working tree itself: the reaper test at `rust/crates/cairn-query/src/tools_documents/import.rs:928-931` builds exactly this state (`std::fs::set_permissions(pages.join("sub"), ... 0o300)` — a directory whose listing is denied). Importing the parent of such a directory through `import_documents` (`import.rs:127` `let entries = list_entries(&root);` → `walk_dir` at `:255`) yields no `Entry` for the subtree, so `process_file` never runs for its files, `report.skipped` is not incremented, and `wiki_import` closes with e.g. `Imported 4 document(s): … 0 skipped, 0 failed.` and `ExitCode::SUCCESS` (`rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:98-147`) — a user mirroring a folder is told the run succeeded while the subtree's documents never reached the wiki.

The contract pins the opposite behavior: spec.md NFR-007 — "A file that cannot be read or converted shall not stop an import or a search: the import shall report it with its reason and continue with the remaining files"; tech.md D-013 — "the import reports every non-hidden entry: a document is created, updated or left unchanged; any other file, and every symlink, is `skipped` with its reason"; ux.md supplies the reason vocabulary for it (`cannot be read: {detail}`, `symbolic link (not followed)`). Every other per-file failure path in `process_file` (unreadable file, oversized, unsupported, conversion failure) does report and continue; only the directory-listing failure is silent.

No BLOCK findings: the reviewed tree otherwise matches the approved contract — the per-file absence reaper with its escape-guard (`import.rs:788-824`, test `:919-962`), the delete-vectors-then-write order (D-005), redaction before store/embed with counts (FR-031, proven against a fake backend in `rust/crates/cairn-cli/tests/wiki_documents_pages.rs:417-477`), namespace isolation guards (`rust/crates/cairn-query/src/tools_km/bundle.rs:154-163`, `validate.rs:77`), fusion with the `#`-sorted keys (`search.rs:192-194`), the 26-tool catalog (`daemon_tools.rs:13`), the re-recorded `wiki --help` golden, and the FR-029 references all check out against spec.md, tech.md and ux.md.