tools: Read, Glob, Grep, RespondToCoordinator
digest: lens ui · BLOCK 1 · WARN 0 · NIT 1
F-ui-01 · BLOCK · rust/crates/cairn-cli/dashboard-assets/static/app.css:1786 · UI-01 · At 1100 CSS pixels and wider the docked table of contents cannot stay in view while the article scrolls, because the new sticky rule is neutralized by the panel's overflow scroll container, so the keep-in-view state ux.md fixes for the reading view is not delivered.
F-ui-02 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:1726 · UI-06 · The `.doc-format` pill repeats every declaration of the existing `.badge` chip instead of extending it, duplicating the token set for one visual role.

## Evidence

### The BLOCK finding (UI-01): docked contents cannot stay in view

ux.md fixes the layout bound (specs/document-wiki/ux.md:254-256): "At 1100 CSS pixels and wider the table of contents docks beside the article and stays in view while it scrolls, as the generated page's does."

The new view's rules are rust/crates/cairn-cli/dashboard-assets/static/app.css:1776-1796:

```css
@media (min-width: 1100px) {
  .doc-layout { grid-template-columns: minmax(0, 1fr) 210px; }
  .doc-toc {
    grid-column: 2;
    grid-row: 1;
    position: sticky;
    top: calc(var(--topbar-h) + 1.25rem);
  }
  .doc-contents summary { display: none; }
}
```

The sticky cannot bind: the nav sits inside the panel card (rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:5 `<section class="panel">`, nav at lines 19-31), and the panel is a scroll container — rust/crates/cairn-cli/dashboard-assets/static/app.css:580-586:

```css
.panel {
  background: var(--bg-1);
  border: 1px solid var(--line-1);
  border-radius: var(--radius-l);
  padding: 1.5rem 1.7rem;
  overflow-x: auto;
}
```

With `overflow-x: auto` and no other overflow declaration, `overflow-y` computes to `auto` per the CSS Overflow rule that visible computes to auto when the other axis is not visible, so `.panel` is the nearest scroll container for the sticky nav. The panel's height grows with its content and never scrolls internally — the page scroll is on the body (`body.app-shell` is `display: grid; min-height: 100vh;`, app.css:200-204, with no overflow) — so the sticky element's constraint rectangle is the panel's own motionless scrollport and the rail scrolls out of view with the article. Nothing between the panel and the nav resets overflow (`.doc-layout`, app.css:1752-1757, and `.site-main`, app.css:571-576, set none), and no later rule restores `overflow-x: visible` on `.panel` (the only `overflow-x` declarations are app.css:585, 1484 sidebar, 1596 `.wiki-body pre`, 1824 `.doc-body table`).

The identical mechanics govern the generated page's rail the contract cites as its reference (`position: sticky` at app.css:1572-1575 inside the same `.panel`, rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html:16-56), so parity holds while the specified keep-in-view state itself is not delivered by any stylesheet line. No screenshot was named in the ask; a wide render of a long page would decide the rendered truth, and the deciding cause is the stylesheet interaction quoted above.

### The NIT finding (UI-06): `.doc-format` duplicates `.badge`

rust/crates/cairn-cli/dashboard-assets/static/app.css:1726-1738 (`.doc-format`) is property-for-property identical to the existing chip at app.css:1165-1178 (`.badge`): `display: inline-flex; align-items: center; padding: 0.08rem 0.6rem; border: 1px solid var(--line-1); border-radius: 999px; background: var(--bg-2); color: var(--text-3); font-size: 0.76rem; font-weight: 600; line-height: 1.55; white-space: nowrap;`. The only difference is the badge's `::before` status dot (app.css:1180-1187), which a format label rightly omits — the duplication is the whole token set for one visual role where a dotless badge variant would serve. Polish only; the visual result matches the system either way.

### Re-verification of the previous attempt's findings

- The attempt-1 BLOCK (scripts block) is fixed. rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:40 now carries `{% block scripts %}<script src="{{ url_for('static', path='/app.js') }}?v={{ asset_version }}"></script>{% endblock %}`, base.html renders that block (rust/crates/cairn-cli/dashboard-assets/templates/base.html:254), and rust/crates/cairn-cli/dashboard-assets/static/app.js:1181-1244 holds the disclosure open through a `matchMedia("(min-width: 1100px)")` listener with change/addListener fallback (lines 1210-1222), sets and clears `aria-busy` on `#wiki-results` around catalog searches (lines 1188-1205), and focuses the `.doc-passage` named by the hash on load and `hashchange` (lines 1227-1243).
- The attempt-1 copy-drift cluster is resolved: every dashboard string I traced now matches ux.md exactly — panel subtitle (wiki.html:10), search label/placeholder/button (wiki.html:20-22), "Searching…" with the `htmx-request` visibility rule (wiki_results.html:22, app.css:1691-1700), "Documents (n)" heading and count (wiki_documents.html:12), table columns "Document"/"Source" with format label (wiki_documents.html:33-42), passage link text `{title} > {heading path}` / `(start of document)` with excerpt and `page id · provenance` meta (wiki_documents.html:17-23, documents.rs:148-164), all four unavailable/keyword-only notes verbatim (documents.rs:41-43, 167-178, 182-192), both empty states (wiki_documents.html:30, 45), breadcrumb, provenance line with the as-written suffix, "Contents" disclosure, "Matched passage" label (document_page.html:6-23, markdown.rs:643-644), format labels Markdown/PDF/Word (documents.rs:50-57), and the not-found and unreadable copy with status codes (documents.rs:211-221, 260-272). The known "Wiki pages" section-heading tension (ux.md literal heading vs NFR-010's differ-only clause, code showing repo headings only) stays with the owner as previously recorded and is not re-reported here.
- Responsiveness and state checks pass in code: the disclosure collapses below 1100px with the nav first in reading order (document_page.html:19-31), the documents section hides while a repo/state filter narrows and no query is entered (wiki_documents.html:11, documents.rs:71-77), a sub-two-character query lists documents instead of searching (documents.rs:46, 72), the no-JS form submit falls back to a full page (wiki.html:20-22), the results region stays polite and busy (wiki_results.html:18, app.js:1188-1205), tab order is field, button, state links, results (wiki.html:20-34), the view has exactly one h1 with body headings shifted one level and capped at h6 (document_page.html:11, markdown.rs:546-565), matched passages carry `tabindex="-1"` with the shared `:focus-visible` ring only (markdown.rs:643, app.css:193-196), all new colors come from theme tokens with no hex values and no animation (app.css:1689-1826), the 320px bound is met by `overflow-wrap` on the provenance path and body plus scrolling tables and code inside the article (app.css:1748-1750, 1817-1825, 1595-1597), and the document template ships no mermaid loader (document_page.html:40 versus wiki_page.html:60-79). No screenshot was named; nothing above rests on a render.