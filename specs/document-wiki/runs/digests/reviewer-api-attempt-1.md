tools: Read, Grep, Glob
digest: lens api · BLOCK 0 · WARN 1 · NIT 1
F-api-01 · WARN · rust/crates/cairn-daemon/src/tools.rs:1243 · API-05 · FR-016 promises that wiki_read on a missing page names the pages that exist, but the implementation answers with a fixed pointer line that names no page (only the section miss names sections), so the spec requirement and the shipped error shape drift.
F-api-02 · NIT · rust/crates/cairn-cli/src/cmds_knowledge/run.rs:397 · API-05 · `cairn wiki show` declares `--db` on its command surface but the dispatch discards the value and the handler opens no store, so the advertised override is silently inert while the sibling `remove` command honors the same flag.

## Evidence

Note on inputs: `specs/document-wiki/runs/review/diff.patch` is unreadable by my tools (the untracked binary fixtures are embedded in full, so Read and Grep refuse the file). I reviewed the 74 changed paths at their working-tree state against the contract (`specs/document-wiki/spec.md`, `tech.md`) instead; everything below is quoted from files I read.

### F-api-01

The contract, specs/document-wiki/spec.md:143 (FR-016):
"IF the page or the section does not exist, THEN the tool shall say so and name the pages or sections that exist."

The page miss names no pages — rust/crates/cairn-daemon/src/tools.rs:1242-1246:
```rust
        Err(_) => {
            return format!(
                "No document page found for '{page_id}'. Use wiki_search to find document pages."
            );
        }
```
The section miss does name what exists — rust/crates/cairn-daemon/src/tools.rs:1308-1324 builds `" Sections: "` plus up to 50 paths, so the same device was available for pages. The non-conforming page-miss wording is pinned as an exact match by rust/crates/cairn-daemon/tests/wiki_documents_mcp.rs:366-370:
```rust
    assert_eq!(
        text,
        "No document page found for 'wiki/documents/ghost'. \
         Use wiki_search to find document pages."
    );
```
and fixed verbatim in specs/document-wiki/ux.md:440 — the contract's copy doc and spec.md's requirement disagree, and the code follows the copy doc, which is why this is WARN (spec/code drift), not BLOCK.

### F-api-02

The flag is declared on the `Show` variant — rust/crates/cairn-cli/src/cmds_knowledge/args.rs:586-593:
```rust
    Show {
        /// Page id, as printed by import and search.
        page_id: String,
        #[arg(long, default_value = None)]
        db: Option<String>,
```
The dispatch discards it — rust/crates/cairn-cli/src/cmds_knowledge/run.rs:395-399:
```rust
        WikiGroup::Show {
            page_id,
            db: _,
            knowledge,
        } => wiki_show(&page_id, knowledge.as_deref()),
```
and the handler opens no store — rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:158-160 resolves only the bundle, while `wiki_remove` (line 193) does use `db_path(db)`. The inert flag mirrors `wiki generate`'s store-only `--db` convention (rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs:116-121), which FR-001 names as the reference, so the contract is not broken — NIT.

### Checked clean (no finding)

- No removed or renamed surface: `WikiGroup` only gains `Import`/`Show`/`Remove` and `Search` only gains `--limit`/`--threshold` with the pinned defaults 20/0.3 (rust/crates/cairn-cli/src/cmds_knowledge/args.rs:552-604); every existing variant keeps its fields.
- MCP: exactly two tools appended after `federated_search` with contract shapes (`query` required, `limit` 10, `threshold` 0.3; `page` required, `section` optional) and read-only annotations (rust/crates/cairn-daemon/src/tools.rs:706-730); `EXPECTED_TOOLS` grows to 26 in catalog order (rust/crates/cairn-daemon/tests/daemon_tools.rs:13,38-39,46).
- Store is additive: `document_embeddings` with `PRIMARY KEY (doc_id, passage_index, model)` in `SCHEMA_SQL` (rust/crates/cairn-store/src/schema.rs:214-224), carry entry and seed row in swap.rs:53,845.
- Isolation guards FR-027: `search_scored` skips `wiki/documents/` unless asked (rust/crates/cairn-query/src/tools_km/bundle.rs:154,161) and `validate_paths_stale` skips it beside `_tasks/` (rust/crates/cairn-query/src/tools_km/validate.rs:77); the page type is `Document` (import.rs:514), collected by no `starts_with("Wiki")` check.
- Exit and error contracts FR-007/FR-023/FR-026: failed import ends with `ImportError::Store`, nothing imported with `NothingImported` (import.rs:194-201), both rendered as `Error:` exit 1; `show`/`remove` on a missing id fail with the reason and touch nothing (wiki_documents.rs:165,190-192).
- Versioning/deprecation API-06: the 24-to-26 tool growth is recorded everywhere the repo announces it — CHANGELOG.md:17-18 under `[Unreleased]`, docs/mcp-tools.md:5,36,68-69, docs/cli-reference.md:326-331, README.md:22,296,331,409, rust/README.md:9, docs/modules/modules.json:740,760,891, skill references tools.md:27-28 and SKILL.md:37,104; the one frozen help case is re-recorded with the new subcommands (rust/golden/cli/cases.json:1025-1027, captured 2026-12-13), matching D-012.
- Dashboard is GET-only: the single new route `/documents/{*page}` (rust/crates/cairn-cli/src/dashboard/mod.rs:1903), the POST pair unchanged at :1907-1908, and the allowlist test covers the new path (:1983).