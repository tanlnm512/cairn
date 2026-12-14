tools: Read, Grep, Glob, RespondToCoordinator

digest: lens ui · BLOCK 0 · WARN 2 · NIT 0

F-ui-01 · WARN · rust/crates/cairn-cli/dashboard-assets/static/app.css:1753 · UI-03 · The reading view releases the panel's overflow clip while giving no wrap rule to its dynamic title and contents entries, so a long unbroken title (file-name-derived titles have none) overflows the page instead of wrapping, breaking the pinned bound that at 320 CSS pixels there is no horizontal page scroll because long titles and heading paths wrap.
F-ui-02 · WARN · rust/crates/cairn-cli/src/dashboard/markdown.rs:577 · UI-02 · Document mode renders every heading one level deeper than written, so a markdown document titled from its first `#` heading shows its `##` sections at h3 — two levels beneath the h1 title and bare of the h2 section styling — where ux.md pins the body's headings "one level beneath the page title" and a DOCX with Heading-1 sections lands those same sections on h2, making the level depend on the source format.

## Evidence

### F-ui-01
No screenshot was named in the ask; judged from code alone — a screenshot of a long-titled document at 320px would have decided it.

The panel that would contain overflow is released for this view (rust/crates/cairn-cli/dashboard-assets/static/app.css:1750-1754):
```css
/* Sticky docking binds to the nearest scroll container: the panel's own
   overflow-x would trap the contents nav, so this view releases it. */
.panel-doc-view {
  overflow-x: visible;
}
```
while the shared `.panel` it overrides is `overflow-x: auto` (app.css:585). The title renders with no wrap safeguard — rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:9-11:
```html
    <span>{{ page.title }}</span>
  </nav>
  <h1>{{ page.title }}</h1>
```
and `.panel h1` (app.css:588-593) sets only margin/size/weight; no `overflow-wrap` or `word-break` exists on it, the breadcrumb span, or the contents entries (document_page.html:26 `<li class="doc-toc-l{{ item.level }}"><a href="#{{ item.anchor }}">{{ item.text }}</a></li>`), which sit in a fixed 210px docked rail (app.css:1774-1776 `grid-template-columns: minmax(0, 1fr) 210px;`). The sibling dynamic strings did get the rule — app.css:1814-1816 `.doc-body { overflow-wrap: break-word; }`, app.css:1739-1741 `.doc-provenance code { overflow-wrap: anywhere; }`, and the global `code { word-break: break-all; }` (app.css:1160) — showing the title and contents text are the omissions. Contract: specs/document-wiki/ux.md:257-259 "At 320 CSS pixels there is no horizontal page scroll: long titles, heading paths, ids and file paths wrap, and wide tables and code scroll inside the article." and specs/document-wiki/spec.md:182 (NFR-009) "The view shall reflow with no horizontal page scroll from 320 CSS pixels wide." The catalog is unaffected: its panel keeps `overflow-x: auto`, so overflow scrolls inside the panel there.

### F-ui-02
No screenshot was named; the heading structure is decided by the renderer code.

Document mode drops the title heading and shifts every remaining heading one level deeper (rust/crates/cairn-cli/src/dashboard/markdown.rs:572-590):
```rust
            if document {
                if !title_heading_seen {
                    title_heading_seen = true;
                    continue;
                }
                let shown = (level + 1).min(6);
```
and the unit test pins the outcome (markdown.rs:764, 768-769): `assert!(html.contains("<h3 id=\"alpha\">Alpha</h3>"), "{html}")` and `assert_eq!(outline[0]["level"], 3)` for a `# Guide` / `## Alpha` document. Contract wording (specs/document-wiki/ux.md:214-215): "The body keeps the document's own order and renders its headings one level beneath the page title, its lists, tables, code blocks and links." — one level beneath the h1 title is h2, but a `#`-titled markdown document's `##` sections render at h3. tech.md pins the shift the code follows (specs/document-wiki/tech.md:1111-1113 "drops the heading that became the title, adds one `#` to every other heading line (six at most)"; D-008 at tech.md:1212 "Every heading but the title heading is shifted one level down."), so the two contract files disagree and the code follows tech.md. The inconsistency is content-dependent: DOCX headings are emitted as `"#".repeat(level)` (rust/crates/cairn-query/src/convert.rs:600-603), so Heading-1 sections land on h2, one level beneath the title, while markdown `##` sections land on h3. Styling consequence: the article's section-divider treatment is bound to h2 only (rust/crates/cairn-cli/dashboard-assets/static/app.css:1583-1593 `.wiki-body h2 { margin-top: 1.9rem; padding-top: 0.9rem; border-top: 1px solid var(--line-1); }`), so the reading view's top-level sections never receive it and the title-to-section scale flattens to the browser's h3 default.