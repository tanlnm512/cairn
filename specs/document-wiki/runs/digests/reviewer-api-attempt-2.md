tools: Read, Grep, Glob, RespondToCoordinator
digest: lens api · BLOCK 0 · WARN 3 · NIT 1
F-api-01 · WARN · rust/crates/cairn-daemon/src/tools.rs:1244 · API-05 · Re-verified still open after the fix round: FR-016 promises that `wiki_read` on a missing page names the pages that exist, but the answer is the fixed pointer line that names no pages (only the section miss names sections), so the spec requirement and the shipped error shape drift.
F-api-02 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:523 · API-05 · The import stores `doc_format: md` for a markdown file while tech.md's stored-frontmatter table pins the value `markdown` (`pdf` and `docx` match exactly), so the durable page artifact still carries a value the contract does not name even though the fix round now maps it at every display.
F-api-03 · WARN · rust/crates/cairn-daemon/src/tools.rs:1277 · API-05 · tech.md promises both MCP tools fit under the daemon's 60k-per-result cap, but `doc_toc` is stored and rendered with no bound (the 2,000-passage cap does not cover headings, nor their length), so a heading-heavy page pushes the `wiki_read` answer past the cap and the daemon's generic `[TRUNCATED]` notice replaces the FR-016 cut notice and swallows the rest of the contents and text.
F-api-04 · NIT · rust/crates/cairn-cli/src/cmds_knowledge/run.rs:397 · API-05 · Re-verified still open: `cairn wiki show` declares `--db` on its command surface but the dispatch discards the value and the handler opens no store, so the advertised override is silently inert while the sibling `remove` honors the same flag.

## Evidence

Note on inputs: `specs/document-wiki/runs/review/diff.patch` is unreadable by my tools (the untracked binary fixtures are embedded in full), so I reviewed the 75 changed paths at their working-tree state against the contract (`specs/document-wiki/spec.md`, `tech.md`, `ux.md`) instead, as the attempt-1 reviewers did. Everything below is quoted from files I read in this session; attempt 1's two findings were re-verified against the current tree, not re-asserted.

### F-api-01

The contract, specs/document-wiki/spec.md:143 (FR-016): "IF the page or the section does not exist, THEN the tool shall say so and name the pages or sections that exist."

The page miss names no pages — rust/crates/cairn-daemon/src/tools.rs:1242-1246:
```rust
        Err(_) => {
            return format!(
                "No document page found for '{page_id}'. Use wiki_search to find document pages."
            );
        }
```
`ReadError::NotFound` carries only the id (rust/crates/cairn-query/src/tools_documents/read.rs:12-16, 21), and no caller lists `DOCUMENT_PAGES_PREFIX` concepts into the answer. The section miss does name what exists — rust/crates/cairn-daemon/src/tools.rs:1308-1325 builds `" Sections: "` plus up to 50 paths — so the device was available for pages too. The non-conforming wording is pinned verbatim by rust/crates/cairn-daemon/tests/wiki_documents_mcp.rs:366-370 and fixed in specs/document-wiki/ux.md:440 ("- Unknown page: `No document page found for '{page}'. Use wiki_search to find document pages.`"), so the contract's copy doc and spec.md's requirement disagree and the code follows the copy doc — WARN (spec/code drift), as in attempt 1.

### F-api-02

The contract's stored-shape table, specs/document-wiki/tech.md:530: `| doc_format | markdown, pdf or docx |`.

The import stores the raw lowercased extension — rust/crates/cairn-query/src/tools_documents/import.rs:330-334 builds `suffix` as `format!(".{}", ext.to_string_lossy().to_lowercase())` and :523 writes it:
```rust
        ("doc_format".to_string(), ys(&suffix[1..])),
```
so a `.md` file yields `doc_format: md`, a value outside the contract's set. Attempt 1 reported the display consequence (F-code-01: dashboard showed raw "md") and the fix round resolved it by mapping at every consumer — rust/crates/cairn-cli/src/dashboard/documents.rs:50-57 `fn format_label(format: &str) -> &str { match format { "md" | "markdown" => "Markdown", ... } }` applied at :107 and :247, and rust/crates/cairn-daemon/src/tools.rs:1163-1170 the same — but the stored artifact itself still disagrees with tech.md's table, and nothing records the deviation. Notably rust/crates/cairn-query/src/tools_documents/read.rs:82-83 defaults a missing `doc_format` to `"markdown"`, the contract's spelling, while the writer never emits it. WARN (spec/schema drift on the durable bundle artifact).

### F-api-03

The contract, specs/document-wiki/tech.md:882-883: "Both read-only; both answer with text only; both fit under the daemon's 60k-per-result cap (`rust/crates/cairn-daemon/src/server.rs:215`)."

The table of contents is stored and rendered unbounded:
- rust/crates/cacrns-query is a typo-guard; the real chain: rust/crates/cairn-query/src/tools_documents/split.rs:70-80 builds `toc` from every heading after the first — `headings.iter().enumerate().skip(1)` — and the cap at :104-105 (`passages.truncate(PASSAGES_MAX)`) truncates only `passages`, never `toc`; a heading's text itself is unbounded (`heading_text` takes the whole line).
- rust/crates/cairn-query/src/tools_documents/import.rs:529 stores it whole: `("doc_toc".to_string(), toc_yaml(&split.toc)),` with `toc_yaml` (:650-661) rendering every entry.
- rust/crates/cairn-query/src/tools_documents/read.rs:110-123 `contents_block` emits every entry with no cut.
- rust/crates/cairn-daemon/src/tools.rs:1277-1281 appends the whole block before the 16k-capped text (`append_cut` bounds only `page.text`):
```rust
    let contents = documents::read::contents_block(&page.toc);
    if !contents.is_empty() {
        out.push_str("\n\n");
        out.push_str(&contents);
    }
```
A document with a few thousand headings (a changelog or API dump; headings with no text beneath form no passage but do form toc entries) or one very long heading line makes the answer exceed 60,000 characters, and rust/crates/cairn-daemon/src/server.rs:224-240 then cuts it with the generic
```rust
        "[TRUNCATED: '{name}' returned {char_count} chars, over the \
         {cap}-char cap. Narrow the query -- e.g. pass a smaller `limit`, ...]"
```
— the tail (rest of the Contents list, the document text and the FR-016 cut notice) is lost, defeating the mitigation spec.md:204 pins ("`wiki_read` answers are bounded and name the sections to continue with (FR-016)"). FR-016's own 16,000-character bound on document text holds; the drifted promise is the cap-fit line in tech.md's Interfaces — WARN.

### F-api-04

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
and the handler opens only the bundle — rust/crates/cairn-cli/src/cmds_knowledge/wiki_documents.rs:158-159 — while the sibling `wiki_remove` (:188, :193) uses `db_path(db)`. The inert flag mirrors `wiki generate`'s store-only `--db` convention, which FR-001 names as the reference, so the contract is not broken — NIT, as in attempt 1.

### Checked clean (no finding)

- API-01/02, CLI surface: `WikiGroup` only gains `Import`/`Show`/`Remove` and `Search` only gains `--limit`/`--threshold` with the pinned defaults 20/0.3 and parsers (`rust/crates/cairn-cli/src/cmds_knowledge/args.rs:552-604`); every existing variant keeps its fields; `run_wiki` stays exhaustive (run.rs:344-424).
- MCP: exactly two tools appended after `federated_search` with the contract shapes (`query` required, `limit` 10, `threshold` 0.3; `page` required, `section` optional) and read-only annotations (rust/crates/cairn-daemon/src/tools.rs:706-730); `EXPECTED_TOOLS` grows to 26 in catalog order (rust/crates/cairn-daemon/tests/daemon_tools.rs:13,38-39,46); the routing line is in (rust/crates/cairn-daemon/src/server.rs:77).
- Store is additive and carried: `document_embeddings` with `PRIMARY KEY (doc_id, passage_index, model)` in `SCHEMA_SQL` (rust/crates/cairn-store/src/schema.rs:214-224), carry entry and seed rows in swap.rs:52-55, 845-846.
- Isolation guards FR-027: `Bundle::search` routes through `search_scored`, which skips `wiki/documents/` unless that prefix is asked (rust/crates/cairn-query/src/tools_km/bundle.rs:137-163); `validate_paths_stale` skips it beside `_tasks/` (rust/crates/cairn-query/src/tools_km/validate.rs:77); `search_wiki`'s type check excludes `Document` (rust/crates/cairn-query/src/tools_km/router.rs:583-585).
- Exit and error contracts FR-007/FR-023/FR-026/FR-030: `ImportError` renders `Error: {path} does not exist.` / `cannot write the store: {reason}.` / `no document could be imported from {path}.` (rust/crates/cairn-query/src/tools_documents/import.rs:86-96, 194-201); the outcome line vocabulary, conflict reason and every closing line match ux.md's pinned strings (import.rs:321-349, 439-442; wiki_documents.rs:26-73, 98-146); `show`/`remove` on a missing id fail with the reason and touch nothing (wiki_documents.rs:160-166, 190-192, import.rs:798-815).
- Search library FR-011/FR-012/FR-024: fusion key `{page id}#{index padded to six digits}`, `rrf_fuse(..., 60)`, rows whose page is gone ignored, whole-word Unicode tokenizer with no stop list (rust/crates/cairn-query/src/tools_documents/search.rs:160-194, keywords.rs:5-55) — matches tech.md steps 3-6 and D-014.
- `strip_private_data` keeps its old behavior by delegating to the counted variant (rust/crates/cairn-query/src/tools_km/util.rs:224-226); `slug_segment` is `pub` and re-exported (util.rs:380, tools_km.rs:89-90); `render_markdown_with_toc` keeps its `(text, link_map)` signature (rust/crates/cairn-cli/src/dashboard/markdown.rs:291-297); the asset pin is 39 (assets.rs:68); the dashboard gains one GET route `/documents/{*page}` with the POST pair unchanged and the allowlist covering the new path (mod.rs:1903, 1907, 1983), 404 not-found and 500 unreadable through `not_found_page` (documents.rs:211-222, 260-272).
- API-06 versioning/records: the one frozen help case is re-recorded with the new subcommands and the new search description (rust/golden/cli/cases.json:10-15, 1025-1027, refreshed 2026-12-13), and the 24-to-26 growth is recorded in docs/mcp-tools.md:5,36,68-69, docs/cli-reference.md:326-331, CHANGELOG.md:16-18, README.md:22,296,331,409, docs/modules/modules.json:740,891, and the skill references (tools.md:27-28, SKILL.md:37,104) — matching D-012.
- Fix-round items this lens touches: the format-label mapping (F-api-02 above) and the provenance wording landed; the reading view now loads app.js in a `scripts` block (document_page.html:40), closing attempt 1's F-ui-01 on the surface I can see — its full re-verification belongs to the ui lens.

Not verified: the exact hunks of the diff (which lines are new versus pre-existing at each of the 75 paths) — the patch file was unreadable as text; the binary fixtures under rust/crates/cairn-cli/tests/fixtures/convert/ were not read; no gates, tests or golden replays were run (read-only role), so the green state the session reports is taken from the session guidance, not observed.