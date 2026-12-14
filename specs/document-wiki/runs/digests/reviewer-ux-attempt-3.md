tools: Read, Grep, Glob, RespondToCoordinator

digest: lens ux · BLOCK 0 · WARN 0 · NIT 1

F-ux-01 · NIT · rust/crates/cairn-cli/dashboard-assets/static/app.css:370 · UX-01 · Anchor jumps in the reading view have no `scroll-padding-top`/`scroll-margin-top` anywhere in the dashboard styles, so the sticky 56px topbar overlays the target of every contents entry and opened passage result, hiding the jumped-to heading and the matched passage's label and first lines at the top of the viewport.

## Evidence

All paths below are under `/Users/tanle/Projects/cairn/`.

`### F-ux-01`

The dashboard shell keeps a sticky header over the scrolling page (`rust/crates/cairn-cli/dashboard-assets/static/app.css:369-377`):

```css
.topbar {
  position: sticky;
  top: 0;
  z-index: 20;
  ...
  min-height: var(--topbar-h);
```

with `--topbar-h: 56px;` at `app.css:149`. A search of `rust/crates/cairn-cli/dashboard-assets/static/app.css` and every file under `rust/crates/cairn-cli/dashboard-assets/templates` finds no `scroll-padding` and no `scroll-margin` rule, so fragment scrolling aligns each target flush with the scrollport top, under the overlaying bar. The reading view's jump targets are plain fragments: the table of contents entries (`rust/crates/cairn-cli/dashboard-assets/templates/document_page.html:26`, `<a href="#{{ item.anchor }}">`) and an opened passage result (`rust/crates/cairn-cli/dashboard-assets/templates/wiki_documents.html:20`, `href="...?passage={{ p.index }}#passage-{{ p.index }}"` resolving to the wrapper `rust/crates/cairn-cli/src/dashboard/markdown.rs:669`, `<div class="doc-passage is-matched" id="passage-{}" tabindex="-1"><p class="doc-passage-label">Matched passage</p>`; focus is delivered by `rust/crates/cairn-cli/dashboard-assets/static/app.js:1227-1237`). This breaks the ux.md clauses "The user activates a passage. The reading view opens with that passage in view, marked, and focus on it." and "Primary action: the table of contents; every entry moves to its heading": the mark, label, focus ring and heading land in the top 56px the bar covers, so a short passage shows only its bottom sliver. The rest of the FR-018 journey is delivered in code (tabindex wrapper, scripted focus, `:focus-visible` ring at `app.css:193`), the topbar veil is translucent, and the generated page view (`rust/crates/cairn-cli/dashboard-assets/templates/wiki_page.html:52`) shares the same behavior as the existing pattern NFR-009 adopts — hence NIT, polish not friction that blocks the journey.