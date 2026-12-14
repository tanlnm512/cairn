tools: Read, Glob, Grep, RespondToCoordinator

digest: lens ui · BLOCK 1 · WARN 3 · NIT 2

F-ui-01 · BLOCK · rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:42 · UI-01 · The reading view loads no app.js (no scripts block, unlike the graph/chains/history/tokens templates), so the matchMedia listener that must hold the contents disclosure open at 1100px and wider never runs while the stylesheet hides the summary there — the docked table of contents ux.md makes the view's primary action renders as an empty rail on every wide load, and the catalog's aria-busy listener and the matched-passage focus listener die with it.
F-ui-02 · WARN · rust/crates/cairn-cli/src/dashboard/documents.rs:96 · UI-01 · The catalog's format label renders the raw stored extension ("md", "pdf", "docx") instead of the labels ux.md pins (Markdown, PDF, Word), so the dashboard disagrees with the contract and with MCP wiki_read, which maps the same stored values through format_label.
F-ui-03 · WARN · rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:13 · UI-01 · The reading view's provenance line opens "Source:" where ux.md pins the prefix "Imported from", a visible deviation of an exact-copy element on the view's most prominent metadata line.
F-ui-04 · WARN · rust/crates/cairn-cli/src/dashboard/documents.rs:205 · UI-01 · The reading view's error states drop ux.md's pinned way out: the not-found page omits the "Import the file again" sentence entirely, and the unreadable page both rewords the reason ("could not be read: x." against the pinned parenthetical form) and omits that sentence too.
F-ui-05 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:1763 · UI-02 · The document TOC indents outline levels 4, 5 and 6 with one shared 0.75rem while level 3 gets none, so nesting beyond the second level renders flat and a document h4 entry sits at the same indent as its h3 parent.
F-ui-06 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:1726 · UI-06 · The new .doc-format chip invents a third neutral label shape (10px radius, transparent fill) beside the .badge pill and the code chip that already label cells in the same catalog region.

## Evidence

### F-ui-01
- document_page.html:16-21 states the dependency: "from 1100px the stylesheet hides the summary and docks the nav beside the article (shell.js-independent, held open by a matchMedia listener in app.js)".
- app.css:1786-1788, inside `@media (min-width: 1100px)`: `.doc-contents summary { display: none; }` — with the `<details class="doc-contents">` (document_page.html:25) closed, a browser renders nothing inside the nav.
- app.js:1212-1216 is the only thing that opens it: `var docked = window.matchMedia("(min-width: 1100px)"); var syncContents = function () { contents.open = docked.matches; }; syncContents();`
- Nothing loads app.js on these views: base.html:253-254 loads only shell.js plus an empty per-view block (`<script src=".../shell.js">`, `{% block scripts %}{% endblock %}`); app.js script tags exist only in chains.html:13, graph.html:123, history.html:21, tokens.html:17 — wiki.html (36 lines) and document_page.html (42 lines) define no scripts block; no template or shell.js references app.js otherwise (grep).
- Same dead script carries ux.md's busy state and focus contract: app.js:1191-1204 sets `aria-busy` on `#wiki-results` around the search request; app.js:1227-1243 focuses the `.doc-passage` (`passage.focus()`, wrapper has `tabindex="-1"` at markdown.rs:643).
- ux.md Reading view: "Primary action: the table of contents"; Layout bounds: "At 1100 CSS pixels and wider the table of contents docks beside the article and stays in view while it scrolls"; States table and NFR-009 pin the busy marking and the focused matched passage.

### F-ui-02
- import.rs:333 lowercases the suffix and :523 stores it raw: `("doc_format".to_string(), ys(&suffix[1..]))`.
- documents.rs:96 passes it through: `"format": concept.ext_str("doc_format").unwrap_or("markdown"),` rendered at wiki_documents.html:40 (`<span class="doc-format">{{ d.format }}</span>`); the reading view path is equally raw (read.rs:80-83 into documents.rs:235, document_page.html:13).
- The canonical mapping exists but only on the MCP surface, cairn-daemon/src/tools.rs:1163-1170: `"md" | "markdown" => "Markdown", "pdf" => "PDF", "docx" => "Word"`.
- ux.md Conventions: "Format labels: `Markdown`, `PDF`, `Word`"; Dashboard copy: 'Format labels: "Markdown", "PDF", "Word"'.

### F-ui-03
- document_page.html:13: `Source: <code>{{ page.source }}</code> · {{ page.format }} ·`.
- ux.md Copy, reading view: 'Provenance line: "Imported from {path} · {format} · {n} passages"'.

### F-ui-04
- documents.rs:204-208 passes only "No imported document exists at this id."; ux.md pins: "No imported document exists at this id. Import the file again with `cairn wiki import PATH`."
- documents.rs:252-255 renders "The page file could not be read: {reason}."; ux.md pins: "The page file could not be read ({reason}). Import its source file again with `cairn wiki import PATH`."
- mod.rs:302-317 `not_found_page` renders title/body/back link and appends nothing.

### F-ui-05
- With the D-008 shift (tech.md:1210-1213) the outline levels run 3-6: markdown.rs:551 `let shown = (level + 1).min(6);`, :560-564 writes `"level": shown`; document_page.html:29 emits `<li class="doc-toc-l{{ item.level }}">`.
- app.css:1763-1767 is the only indent rule: `.doc-toc-l4, .doc-toc-l5, .doc-toc-l6 { padding-left: 0.75rem; }` — no `.doc-toc-l3` rule exists (grep over app.css), so document-h2 entries sit flush and document-h3/h4/h5 entries all share one indent.

### F-ui-06
- app.css:1726-1732 `.doc-format`: `border: 1px solid var(--line-1); border-radius: var(--radius);` (10px, no background).
- Existing label primitives in the same region: `.badge` app.css:1165-1178 (`border-radius: 999px; background: var(--bg-2)`, used for the State cells at wiki_results.html:39-40) and the `code` chip app.css:1153-1161 (`border-radius: var(--radius-s); background: var(--bg-2)`, used for the Source path at wiki_documents.html:40).

## Not verified
- specs/document-wiki/runs/review/diff.patch could not be read by any line tool (the PDF/DOCX fixtures are embedded in full under the untracked headings, so the file is binary to Read/Grep); I reviewed the 74 named paths' current working-tree contents against the contract instead. Hunk-level attribution inside modified files (app.css, app.js, wiki.html, _filters.html, mod.rs) rests on the paths list, not the patch.
- ux.md Copy names a "Wiki pages" section heading while spec NFR-010 says the catalog differs only by its documents section and the search-field wording; the code shows repo-name headings only (wiki_results.html:26-30). Not counted as a finding — the two contract sentences are in tension and need a ruling.
- No screenshot was named; every finding above is grounded in markup, styles, or Rust as quoted. Whether the empty docked TOC rail (F-ui-01) also shifts the article column is layout arithmetic from app.css:1746-1789, not an observed render.