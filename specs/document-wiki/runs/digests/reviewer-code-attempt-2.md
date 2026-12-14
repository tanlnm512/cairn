tools: Read, Grep, Glob, RespondToCoordinator
digest: lens code · BLOCK 0 · WARN 2 · NIT 0
F-code-01 · WARN · rust/crates/cairn-cli/src/dashboard/documents.rs:327 · CODE-02 · The FR-019 link map is built from targets extracted after HTML escaping, so a relative link whose target holds `&`, `<` or `>` (for example `[see](Q&A.md)` between two imported documents) is resolved against the escaped name, matches no recorded source, builds no href, and renders as literal text instead of opening the linked page.
F-code-02 · WARN · rust/crates/cairn-query/src/tools_documents/import.rs:771 · CODE-06 · Every import reaps `document_embeddings` rows whose doc_id is absent from the bundle of this run, so an import pointed by `--knowledge` at a different bundle while the store stays the workspace default silently deletes the workspace pages' passage vectors (search degrades to keyword-only until re-import), and the reap runs even when the import then exits with an error.

## Evidence

### F-code-01
FR-019 (spec.md): "WHERE a document links to another file by a relative path and that file is itself an imported document page, the reading view shall render the link so that it opens that page".

The target list is harvested from escaped text, so targets come back in escaped form (`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/src/dashboard/markdown.rs:372`):

```
let mut rest = html_escape(raw, false);
while let Some((token, _, end)) = next_inline_token(&rest) {
```

The map builder then resolves that escaped name against real file-system paths and escapes it a second time for the key (`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/src/dashboard/documents.rs:297-309`):

```
for target in inline_link_targets(&page.text) {
```
```
let joined = base.join(path_part);
let cid = sources
    .get(&joined)
    .cloned()
    .or_else(|| canonical_match(&joined, sources))?;
```
```
// The renderer parses escaped text, so the key is the escaped target.
map.insert(html_escape(&target, false), href);
```

Trigger: import `Q&A.md` and a sibling `guide.md` holding `[see](Q&A.md)`; the harvested target is `Q&A.md`, `base.join("Q&A.md")` equals no recorded `doc_source` and `canonicalize` of the nonexistent escaped path fails, so `resolve_doc_link` returns `None` and no entry is built — and even a built entry would carry the double-escaped key `Q&amp;A.md`, which can never equal the renderer's single-escaped lookup at `markdown.rs:78` (`doc_links.get(target)`). The renderer then falls through to `out.push_str(&rest[start..end])` (`markdown.rs:93`): the link to an imported page renders as plain text. Targets without `&`/`<`/`>` resolve correctly; the failure is silent and fails the FR-019 promise exactly for names that contain those characters.

### F-code-02
The reap takes its live set from this run's bundle but deletes across the whole shared table (`/Users/tanle/Projects/cairn/rust/crates/cairn-query/src/tools_documents/import.rs:183-192`):

```
if let Some(conn) = conn.as_ref() {
    let live: HashSet<String> = bundle
        .list_concepts(Some(DOCUMENT_PAGES_PREFIX))
        .into_iter()
        .collect();
    reap_orphan_vectors(conn, &live);
```
```
fn reap_orphan_vectors(conn: &Connection, live: &HashSet<String>) {
    ...
    for doc_id in rows.flatten().collect::<Vec<_>>() {
        if !live.contains(&doc_id)
            && let Err(e) = conn.execute(
                "DELETE FROM document_embeddings WHERE doc_id = ?1",
```

`bundle` is `Bundle::new(&request.knowledge)` and `conn` is `open_store(&request.db)` (`import.rs:128-133`): the two overrides of FR-001 are independent. Trigger: a workspace whose store holds vectors for its imported pages, then `cairn wiki import /tmp/other --knowledge /tmp/other-bundle` (default `--db`); the reap deletes every workspace page's vectors because those ids are not in the other bundle, so `cairn wiki search` afterwards answers keyword-only with the awaiting note until the next local import re-embeds. The contract sanctions reaping rows whose page file is gone (tech.md step 10, threat table "an orphan row or a missing page … the next import reaps them"); deleting rows of pages that still exist in another bundle goes beyond it, and the loss is silent (no outcome line names it). Note also that the reap at `import.rs:183` runs before the error returns at `:194-201`, so a run that ends `Error: no document could be imported from {path}.` still reaps first.

### Attempt-1 findings, verified against the tree
- The attempt-1 BLOCK (the reading view loaded no app.js, so the matchMedia listener that must hold the contents disclosure open at 1100px never ran) is fixed: `document_page.html:40` now carries the `scripts` block loading app.js (base.html:254 defines it), app.js:1210-1221 syncs `.doc-contents` to `matchMedia("(min-width: 1100px)")` with change/addListener fallback, app.js:1188-1205 sets and clears `aria-busy` on `#wiki-results`, app.js:1227-1243 focuses the matched `#passage-N`, and app.css:1776-1795 hides the summary and docks the nav from 1100px.
- The attempt-1 copy drifts are resolved: the outcome lines, `as written` placement, redaction and embedding lines (`wiki_documents.rs:26-147`), the provenance line and as-written suffix (`document_page.html:12-15`), the MCP as-written line and cut notices (`tools.rs:1149-1150, 1255-1305`) and the catalog copy (`wiki_documents.html`, `wiki_results.html`) all match ux.md verbatim where traced.
- The attempt-1 api note on the `wiki_read` page-miss answer stands as a contract-internal tension, not re-asserted: the page-miss text (`tools.rs:1242-1246`) is the exact sentence ux.md pins (`No document page found for '{page}'. Use wiki_search to find document pages.`) and names no existing pages, while spec FR-016 says the tool "shall say so and name the pages or sections that exist"; the section-miss answer does list up to 50 section paths (`tools.rs:1308-1325`). The wording is ux.md-fixed, so this stays with the owner like the known catalog-heading tension.
- FR-016's 16,000-character bound and continuation notice are implemented in `read.rs:159-187` with both ux.md wordings, including the D-011 terminal pointer.

### Checks that found no defect
Contract fidelity traced on the main paths: import outcome table and exit codes (`import.rs`, `wiki_documents.rs:78-148`, tests `wiki_documents_import.rs`, `wiki_documents_reimport.rs` including concurrency and no-duplicate-vector store counts); unchanged pages never rewritten (mtime assert in the reimport test); redaction counting through the one regex set (`tools_km/util.rs:242-266`, `strip_private_data` now delegates, so existing callers see identical text); namespace guards (`bundle.rs:153-163`, `validate.rs:77`); store table, swap carry and seed (`schema.rs:214-224`, `swap.rs:52-55, 845-846`); split/fence/heading rules mirror the renderer and are unit-tested; fusion keys and tie-breaks (`search.rs`, `rrf_fuse` reuse); MCP catalog grows to exactly 26 with the two names last (`daemon_tools.rs:13-40`), both tools read-only, no new dashboard POST route (`mod.rs:1901-1908`), NFR-001 escape-first rendering held in document mode (mermaid stays a code block, `markdown.rs:491`, `:731-744`); golden `wiki --help` re-recorded with a `refreshed` marker (`rust/golden/cli/cases.json:10-15, 1024-1029`); docs (cli-reference, mcp-tools, CHANGELOG, READMEs, modules.json) all state 26 tools and the new surface. Tests are real end-to-end runs through the binaries with observable assertions; the 200 ms budget is asserted only under `cfg!(debug_assertions) == false` (`wiki_documents_ranking.rs:157`).

## Not verified
- The binary test fixtures (`rust/crates/cairn-cli/tests/fixtures/convert/*.pdf|docx`) were read only through their use in tests; the diff file is unreadable as text, so per the session guidance I reviewed the 75 changed paths at working-tree state, not as hunks — a deletion or reordering inside a changed file outside the regions I read would not be visible to me.
- `rust/golden/dump/self-corpus.norm.txt` (changed path): I did not diff its content; the session states the frozen-oracle replays were re-recorded and are green, and the guardrails forbid re-running them.
- Gates (`make gates`, `cargo xtask parity --store self`, `cargo xtask cli-golden`) were not run by me; their green state is the session's claim, not my observation.
- `brainstorms/*.md` and `docs/diagrams/*` changes were not inspected file by file; they are documentation-side artifacts of the same change and out of the code lens's deciding path.