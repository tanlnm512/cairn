tools: Read, Grep, Glob, RespondToCoordinator
digest: lens ui · BLOCK 0 · WARN 1 · NIT 4
F-ui-01 · WARN · rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:11 · UI-03 · The reading view's page title, breadcrumb title, and table-of-contents entries carry no wrap guard while the view releases the panel's overflow clipping, so a long unbroken title or heading overflows the card into page-level horizontal scroll, against ux.md's pinned bound that long titles wrap with no horizontal page scroll from 320 CSS pixels.
F-ui-02 · NIT · rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:22 · UI-01 · The docked contents state ux.md specifies at 1100 CSS pixels and wider exists only under scripting: the `<details>` ships closed and the stylesheet hides its summary there, so without JavaScript the docked rail renders as an empty bordered box and the view's primary action is unreachable.
F-ui-03 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:1800 · UI-05 · The matched-passage wash is a one-off `color-mix(in srgb, var(--accent) 8%, transparent)` where the design system defines and everywhere else uses the canonical soft-accent token `--accent-soft`.
F-ui-04 · NIT · rust/crates/cairn-cli/src/dashboard/documents.rs:214 · UI-05 · The reading view's not-found and unreadable error states render through `not_found_page` as bare unstyled HTML outside the dashboard shell, while every other state of the same feature — including the catalog's unreadable-manifest error — is a themed `base.html` page.
F-ui-05 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:1766 · UI-02 · The reading-view table of contents emits per-level classes down to level 6 but the stylesheet gives levels 3 through 6 one identical indent, so a deep document's nesting reads flat in its primary navigation.

## Evidence

### F-ui-01
`/Users/tanle/Projects/cairn/specs/document-wiki/ux.md:257-259` — "At 320 CSS pixels there is no horizontal page scroll: long titles, heading paths, ids and file paths wrap, and wide tables and code scroll inside the article."

`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:6-11` — the title renders outside the guarded article, twice:
```
    <span>{{ page.title }}</span>
  </nav>
  <h1>{{ page.title }}</h1>
```
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:1814-1816` — the wrap guard covers only the article:
```
.doc-body {
  overflow-wrap: break-word;
}
```
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:1739-1741` — `.doc-provenance code { overflow-wrap: anywhere; }` guards the source path; no rule guards the h1, the breadcrumb (`.wiki-breadcrumb`, app.css:1541-1545), or `.wiki-toc` entries (app.css:1672-1680). The panel clipping that would contain the overflow is explicitly released for this view — app.css:1752-1754:
```
.panel-doc-view {
  overflow-x: visible;
}
```
so an unbroken token in a file-name or PDF-metadata title escapes the card to page scroll. The design system's own rule for dynamic titles guards them — app.css:888-890:
```
.panel-title {
  min-width: 0;
  overflow-wrap: anywhere;
```
No screenshot was named; the defect is traced from the explicit CSS, not a render.

### F-ui-02
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:22` — the disclosure ships closed: `<details class="doc-contents">`. `/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:1790-1792` — inside `@media (min-width: 1100px)`: `.doc-contents summary { display: none; }`. `/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.js:1213-1215` — the only opener is the script: `contents.open = docked.matches;`, and the file's own comment (app.js:1207-1209) states "without scripting it stays collapsed at every width." ux.md:254-256 pins the wide state ("the table of contents docks beside the article and stays in view while it scrolls") and names the table of contents the view's primary action (ux.md:204-206); with scripting off at 1100px and wider the summary is hidden and the details closed, so the nav renders as an empty bordered box. ux.md fixes no-JS behavior only for the catalog search, hence NIT.

### F-ui-03
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:1795-1801`:
```
.doc-passage {
  margin: 0.6rem 0;
  padding: 0.65rem 0.85rem;
  border: 1px solid var(--accent);
  border-radius: var(--radius);
  background: color-mix(in srgb, var(--accent) 8%, transparent);
}
```
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:157` — `--accent-soft: color-mix(in srgb, var(--accent) 14%, transparent);` is the existing token for this role, used throughout (e.g. app.css:283, 332, 643, 881, 1033).

### F-ui-04
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/src/dashboard/documents.rs:214-222` — both `ReadError` branches call `not_found_page(...)` ("Document not found" / "This document page cannot be read"); `/Users/tanle/Projects/cairn/rust/crates/cairn-cli/src/dashboard/mod.rs:309-315` renders it as raw HTML with no `base.html`, no stylesheet, and no shell:
```
        Html(format!(
            "<html><head><title>cairn dashboard</title></head><body>\n<h1>{title}</h1>\n\
             <p>{body}</p>\n<p><a href=\"{back_href}\">{back_label}</a></p>\n</body></html>\n"
```
Contrast: the same feature's catalog error is a themed template — `/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/templates/wiki_unreadable.html:1` `{% extends "base.html" %}`. ux.md:469-470 pins the wording (which matches); the chrome is unspecified, hence NIT.

### F-ui-05
`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:26` — `<li class="doc-toc-l{{ item.level }}">`, levels 2–6 (`/Users/tanle/Projects/cairn/rust/crates/cairn-cli/src/dashboard/markdown.rs:577-590` emits every shifted level into the outline). `/Users/tanle/Projects/cairn/rust/crates/cairn-cli/dashboard-assets/static/app.css:1766-1771`:
```
.doc-toc-l3,
.doc-toc-l4,
.doc-toc-l5,
.doc-toc-l6 {
  padding-left: 0.75rem;
}
```
All four levels share one indent, so depth below level 3 is invisible in the outline; the generated-page TOC this reuses needed only one step (`wiki-toc-l3`, app.css:1668-1670). ux.md pins no per-level indent, hence NIT.