# UX: document-wiki

**Spec**: [spec.md](spec.md)
<!-- The user-facing contract for document pages: the terminal commands, the
     two MCP tools and the dashboard's wiki catalog and reading view. Every
     string below is exact; {braces} mark values the system fills in. It is
     grounded in the FR and NFR ids of spec.md so the UX and UI lenses can
     check the built experience against it. -->

## Conventions used below

- `PATH` is the file or directory the user names; `PAGE-ID` a document page id;
  `QUERY` the search text.
- `{file}` is the file's path under the imported folder (for a single file, its
  name); `{id}` the page id; `{n}`, `{e}`, `{a}` counts of passages — all,
  embedded, awaiting embedding.
- `{r}` is a number of redactions: in a file's outcome line those the import
  made in that file, in the redaction line the run's total, with `{d}` the
  documents they are in. `{w}` is the number of document pages imported as
  written.
- An import redacts each document's private blocks and credential-shaped
  strings before it is stored or embedded, unless it runs with `--no-redact`.
  A page imported that way is marked as written — on its outcome line in the
  import report and wherever the page is presented — in the wording given
  under Copy & feedback.
- The text a page holds begins at the document's first content line; the blank
  lines that open a document and a leading byte-order mark are not stored.
- Provenance labels reuse the words knowledge search prints today: `semantic`,
  `semantic (hash backend)` and `lexical`.
- A heading path is written the same way on every surface: the text of the
  passage's heading preceded by each enclosing heading's text, joined with
  ` > `; the first heading is left out when the page title was taken from it,
  and the path is empty for text before the first heading and for text directly
  under that title heading.
- Format labels: `Markdown`, `PDF`, `Word`.

## Flows
### Import documents (FR-001, FR-002, FR-003, FR-008, FR-009, FR-010, FR-022, FR-023, FR-030, FR-031, FR-032)
1. The user is in the workspace, at a terminal, with a folder of notes, PDFs and
   Word files. No document page exists yet.
2. The user runs `cairn wiki import PATH`. As each file is handled the command
   prints one line for it, in path order; a created page names its id, its
   passage count and how many passages were embedded. Private blocks and
   credential-shaped strings are redacted before a page is stored or embedded:
   a file the import redacted also names how many, and when any were made a
   redaction line after the count line gives the total. With `--no-redact` a
   file is stored exactly as written and its line says `as written`.
3. The command ends with its closing lines and exits 0. A skipped file
   carries its reason and does not stop the run. With no embedding backend a
   warning goes to stderr, pages are stored anyway and the closing lines give
   the number awaiting embedding. When nothing could be imported, or the store
   cannot be written, the command prints an error on stderr and exits 1.

### Preview an import (FR-004, FR-031, FR-032)
1. Same entry point; the user is unsure what an import would do.
2. The user runs `cairn wiki import PATH --dry-run`. The command prints the
   same lines with each outcome worded as what would happen, the redaction
   each file would get included, so the user sees what would be redacted.
   With `--dry-run --no-redact` the lines read `as written` and nothing is
   counted as a redaction.
3. The closing line says nothing was written. No page, passage, vector or store
   is created. The exit code follows the same rules, without a failure outcome.

### Import again (FR-005, FR-006, FR-021, FR-025, FR-031, FR-032)
1. The user edited one file, added another and left the rest; a backend is
   available now although it was not at the first import.
2. The user runs the same command again. The edited file reads `updated` with
   the same page id; the new file reads `created`; the others read `unchanged`,
   and those that lacked vectors now report passages embedded.
3. No document has a second page. Files deleted from the folder keep their
   pages. A file whose id belongs to a page imported from elsewhere with other
   text is skipped with the recorded location in the reason.
4. A file is compared with its page under this import's redaction setting. A
   page imported redacted and imported again with `--no-redact`, or the
   reverse, reads `updated` when the text differs and takes the new setting; a
   page whose text is the same under both settings reads `unchanged` and keeps
   its record.

### Search from the terminal (FR-011, FR-012, FR-013, FR-024)
1. The user looks for something they read in an imported document.
2. The user runs `cairn wiki search QUERY`. The generated-page matches print
   exactly as before; below them the document passages print best first, each
   with its provenance label, heading path, page id and excerpt.
3. With no match the command says so and exits 0. When passages await embedding
   or the backend is unavailable, one line after the results says that the
   answer holds keyword matches and why.

### Print a page (FR-026)
1. The user has a page id from an import or a search.
2. The user runs `cairn wiki show PAGE-ID`. The title, the source file, the
   table of contents and then the document text print. A page imported as
   written says so in one line after its source.
3. An unknown id prints an error on stderr and exits 1.

### Remove a page (FR-007)
1. The user no longer wants a document in the wiki.
2. The user runs `cairn wiki remove PAGE-ID`. There is no prompt: the command
   removes the page and its passage vectors at once and confirms on one line.
3. Other pages are untouched; search no longer returns the document. An unknown
   id prints an error on stderr, deletes nothing and exits 1.

### Agent searches and reads through MCP (FR-014, FR-016)
1. An agent connected to the workspace's MCP server needs what a document says.
2. It calls `wiki_search` with a question or keywords and receives the matching
   passages, each naming the page id and the heading path to read.
3. It calls `wiki_read` with that page id, and a heading path to read one
   section. A long answer is cut and names the sections to continue with; an
   unknown page or section is reported together with what does exist. A page
   imported as written says so in one line after its source, in a page answer
   and in a section answer. No tool imports, changes or removes anything.

### Search in the dashboard and open a result (FR-015, FR-018)
1. The user opens Wiki in the sidebar. The catalog lists the generated pages as
   before and, below them, a Documents section with every imported document.
2. The user types into the search field. After a short pause the results region
   shows "Searching…"; when the answer arrives the region updates in place with
   the generated pages that match, then up to ten document passages.
3. The user activates a passage. The reading view opens with that passage in
   view, marked, and focus on it. With scripting off, the Search button submits
   the form and the same results load as a page.

### Read a document in the dashboard (FR-017, FR-019)
1. The user opens a document from the catalog or from a search result.
2. The reading view shows the breadcrumb, the title, where the document was
   imported from, the table of contents and the document with its headings,
   lists, tables and code. A page imported as written says so in its
   provenance line.
3. A link in one document to another imported document opens that document's
   reading view, at the linked heading when the link names one; a link to
   anything not imported reads as plain text.

### Check what awaits embedding (FR-020)
1. The user imported documents without an embedding backend and has one now.
2. `cairn wiki status` prints its usual page report and then one line with the
   number of document pages, their passages, how many await embedding and how
   many pages were imported as written.
3. Running the import again embeds what was missing; the awaiting-embedding
   count then reads zero.

## Screens & surfaces
### `cairn wiki import PATH [--dry-run] [--no-redact] [--db PATH] [--knowledge PATH]`
- **Purpose**: bring documents into the wiki of the current workspace and keep
  them current.
- **Primary action**: the import itself, on the command line; `--dry-run` is the
  preview; `--no-redact` stores the documents as written instead of redacted.
- **Layout & hierarchy**: one outcome line per file, then the closing count
  line, then the redaction line when the import made redactions, then the
  embedding line. The outcome word opens the line so a scan down the left edge
  shows what happened; `as written` and the redaction count close the detail.

### `cairn wiki search QUERY [--limit N] [--threshold F] [--db PATH] [--knowledge PATH]`
- **Purpose**: find passages in imported documents, after the generated-page
  matches the command has always printed.
- **Primary action**: the query.
- **Layout & hierarchy**: unchanged page lines first; then a heading line with
  the number of passages; then one block per passage of three lines — label
  and heading path, page id, excerpt.

### `cairn wiki show PAGE-ID [--db PATH] [--knowledge PATH]`
- **Purpose**: read a document page in the terminal or pipe it elsewhere.
- **Primary action**: naming the page.
- **Layout & hierarchy**: title line, source line, the as-written line for a
  page imported as written, blank line, the contents as a nested list, blank
  line, the document markdown as stored.

### `cairn wiki remove PAGE-ID [--db PATH] [--knowledge PATH]`
- **Purpose**: take one document out of the wiki.
- **Primary action**: naming the page; it takes effect at once.
- **Layout & hierarchy**: a single confirmation line.

### `cairn wiki status`
- **Purpose**: see the state of the wiki, now including documents.
- **Primary action**: none; it is a report.
- **Layout & hierarchy**: the existing report unchanged, then one line for
  document pages, with the number imported as written.

### MCP `wiki_search`
- **Purpose**: let an agent find passages in imported documents.
- **Primary action**: `query`.
- **Layout & hierarchy**: a count line, then numbered passages of four lines:
  title and heading path, page id, match kind, excerpt. Notes follow the list.

### MCP `wiki_read`
- **Purpose**: let an agent read a page or one section of it.
- **Primary action**: `page`, narrowed by `section`.
- **Layout & hierarchy**: a title line, a source line, the as-written line for
  a page imported as written, the contents list, then the text; a cut answer
  ends with the sections to continue with.

### Wiki catalog (dashboard)
- **Purpose**: browse generated pages and imported documents, and search both.
- **Primary action**: the search field at the top of the panel, labelled
  "Search", with the "Search" button after it; the state links keep their row.
- **Layout & hierarchy**: the results region holds two labelled sections in this
  order — "Wiki pages" (unchanged: grouped by repo, table of Page and State)
  and "Documents". Without a query, Documents is a table with the columns
  "Document" (title linking to the reading view, followed by its one-line
  excerpt) and "Source" (the file's path under the imported folder, with a
  format label). With a query, Documents is a list of passages: a link of title
  and heading path, the excerpt below it, and the page id with the provenance
  label on the last line.

### Reading view (dashboard)
- **Purpose**: read one imported document and move around it.
- **Primary action**: the table of contents; every entry moves to its heading.
- **Layout & hierarchy**: breadcrumb "Wiki / Documents / {title}"; the title as
  the page's single level-1 heading; one line of provenance (source file,
  format, passage count, and "Imported as written" for a page imported as
  written); the table of contents as a navigation landmark; the
  document body. The body keeps the document's own order and renders its
  headings one level beneath the page title, its lists, tables, code blocks and
  links. When the page title was taken from the document's first heading, that
  heading is shown once, as the page title. A matched passage is marked and
  labelled "Matched passage". A generated page's state and staleness badges and
  its previous/next pager do not appear.

## States
| Screen / flow | Empty | Loading | Populated | Error | Disabled / unauthorized |
|---|---|---|---|---|---|
| Wiki catalog — Documents section | "No documents imported yet — import some with `cairn wiki import PATH`." | Rendered with the page; the section reads nothing from the store | Table of documents: title, excerpt, source path, format label | Never fails on its own: the page files are read directly | None — the dashboard is read-only and loopback-only |
| Wiki catalog — search | No generated-page match: the existing copy. No passage match: "No document passages match — try other words, or an exact term such as a name or code." | "Searching…" as a status line in the results region, which is marked busy until the results replace it | Up to ten passages, each with title, heading path, excerpt, page id and provenance label | "Document search is unavailable: …" naming a missing or unreadable store; the generated-page results still show | None |
| Reading view | Not applicable — a page always has a document | Normal page load | Title, provenance, table of contents, document; a page imported as written says so in the provenance line | Not found, and unreadable document, each on its own page as worded below | None |
| No embedding backend | — | — | Results are keyword matches: one notice says how many passages await embedding, or that the backend is unavailable | — | — |
| `cairn wiki import` | "Error: no document could be imported from {path}." and exit 1 | Not applicable — lines print as files are handled | Outcome lines, count line, redaction line when there were redactions, embedding line | "Error: {path} does not exist."; "Error: cannot write the store: {reason}." — both exit 1 | None |
| `cairn wiki search` | "No document passages matching '{query}'." | Not applicable | Page lines, then passage blocks | Store missing or unreadable: "Document search is unavailable: …" after the page lines; the command still exits 0. A missing backend degrades to keyword matches | None |
| `cairn wiki show` / `remove` | "Error: no document page with id '{id}'." and exit 1 | Not applicable | The page, with its as-written line where it applies, or the removal confirmation | The same not-found error | None |
| MCP `wiki_search` | "No document passages matching '{query}'."; with no import, the line that tells the user how to import | Not applicable | Numbered passages | Never an error: a missing backend gives keyword matches with a note, and a missing or unreadable store is reported in a note | Read-only; needs no write permission |
| MCP `wiki_read` | "No document page found for '{page}'. Use wiki_search to find document pages." | Not applicable | Page or section, with the as-written line where it applies | Unknown section, and the cut notice, as worded below | Read-only; needs no write permission |

## Accessibility & responsiveness (NFR-009)
- **Keyboard & focus**: Catalog — tab order is the search field, the Search
  button, the state links, then the result links; typing never moves focus, and
  after the results update focus stays in the field. Reading view — the table
  of contents comes before the article in the reading order, so a keyboard user
  reaches it without passing the document; its entries are ordinary links. When
  a passage result is opened, focus moves to the matched passage, which is
  programmatically focusable and shows the focus ring only when reached by
  keyboard. Nothing traps focus and no dialog is added.
- **Semantics & contrast**: The catalog and the reading view sit in the shell's
  main landmark. The breadcrumb is a navigation landmark named "Breadcrumb" and
  the table of contents one named "On this page". The page has exactly one
  level-1 heading; the document's headings follow beneath it in their own order.
  The two catalog sections are headed by level-2 headings. Passages form a list,
  one item per passage; each item's link is named by the document title and
  heading path, and the excerpt, page id and provenance label are plain text
  beside it, so no link name runs to the length of an excerpt. The results
  region announces updates politely and is marked busy while a search runs;
  "Searching…" is a status message. Provenance and format are written as text,
  never shown by colour alone, as is the "Imported as written" mark of a page
  imported with `--no-redact`; the matched passage carries the words "Matched
  passage". All colours come from the dashboard's existing theme tokens, so the
  existing contrast holds in both themes, and the shared focus ring marks
  keyboard position. The view adds no animation.
- **Layout bounds**: At 1100 CSS pixels and wider the table of contents docks
  beside the article and stays in view while it scrolls, as the generated page's
  does. Below that width it becomes a disclosure titled "Contents", collapsed,
  above the article. At 320 CSS pixels there is no horizontal page scroll: long
  titles, heading paths, ids and file paths wrap, and wide tables and code
  scroll inside the article. Terminal output is plain text with no colour
  dependence and wraps on narrow terminals.

## Copy & feedback
### Commands and options
- `cairn wiki import` — "Import documents as wiki pages: markdown, PDF and DOCX."
  - `PATH` — "File or directory to import; a directory includes its subfolders."
  - `--dry-run` — "Show what would be imported and write nothing."
  - `--no-redact` — "Import documents exactly as written, without redacting private blocks and credential-shaped strings."
  - `--db` — "Store database path (default: the workspace's store)."
  - `--knowledge` — "Knowledge bundle override."
- `cairn wiki search` — "Search the wiki: generated pages and imported document passages."
  - `QUERY` — "Query text."
  - `--limit` — "Most document passages to print."
  - `--threshold` — "Similarity a passage found by meaning must reach, from 0.0 to 1.0."
- `cairn wiki show` — "Print an imported document page."
  - `PAGE-ID` — "Page id, as printed by import and search."
- `cairn wiki remove` — "Remove an imported document page with its passages."
  - `PAGE-ID` — "Page id, as printed by import and search."

### `cairn wiki import`
An outcome line is the outcome word, `{file}`, and a detail, separated by at
least two spaces.

- Created: `created  {file}  page {id}, {n} passage(s), {e} embedded`
- Created with passages left out: `created  {file}  page {id}, {n} passage(s), {t} not indexed, {e} embedded`
- Created with redactions: `created  {file}  page {id}, {n} passage(s), {e} embedded, {r} redacted`
- Created as written, with `--no-redact`: `created  {file}  page {id}, as written, {n} passage(s), {e} embedded`
- Updated: as created, with the word `updated`.
- Unchanged: `unchanged  {file}  page {id}`
- Unchanged, now embedded: `unchanged  {file}  page {id}, {e} passage(s) embedded`
- Unchanged, file moved: `unchanged  {file}  page {id}, now at {path}`
- Skipped: `skipped  {file}  {reason}`
- Failed: `failed  {file}  page {id}, store write failed: {reason}`

Dry-run outcome words: `would create`, `would update`, `would leave unchanged`,
`would skip`.

On a created and an updated line alike, `as written` follows the page id when
the import ran with `--no-redact`, and `, {r} redacted` ends the detail when
the import made redactions in the file; neither item appears otherwise. An
unchanged line carries neither.

Skip reasons:

- `not valid UTF-8`
- `cannot be converted: {detail}`
- `no extractable text`
- `file is larger than 10 MiB ({size} bytes)`
- `unsupported file type ({extension})`
- `symbolic link (not followed)`
- `cannot be read: {detail}`
- `page id {id} is already imported from {path}; remove it first with cairn wiki remove {id}`

Closing lines:

- Import: `Imported {n} document(s): {c} created, {u} updated, {s} unchanged, {k} skipped, {f} failed.`
- Dry run: `Dry-run: {n} document(s) would be imported: {c} created, {u} updated, {s} unchanged, {k} skipped; nothing was written.`
- Redactions, on its own line after the count line and only when there were any:
  - Import: `Redacted {r} private block(s) and credential-shaped string(s) in {d} document(s) -- import again with --no-redact to store a document as written.`
  - Dry run: `Would redact {r} private block(s) and credential-shaped string(s) in {d} document(s) -- import with --no-redact to store a document as written.`
- All passages embedded: `Embedded {e} passage(s).`
- Some await embedding, on its own line after the count line and any redaction
  line:

  ```
  Embedded {e} passage(s); {a} awaiting embedding -- run `cairn wiki import PATH` again once an embedding backend is available.
  ```

- Dry run with no backend, on stderr: `Warning: no embedding backend is available; passages would be stored without embeddings.`
- Import with no backend, on stderr: `Warning: no embedding backend is available; passages are stored without embeddings.`
- Passages left out of a long document are reported in that file's outcome line
  (`{t} not indexed`), not repeated on stderr.

Errors, on stderr, exit 1:

- `Error: {path} does not exist.`
- `Error: no document could be imported from {path}.`
- `Error: cannot write the store: {reason}`

### `cairn wiki search`
Page lines are unchanged. When documents are imported the command adds:

- Heading line: `{n} document passage(s) for '{query}':`
- Passage, three lines:
  `  [{label}] {title} > {heading path}` — `{label}` is `semantic`,
  `semantic (hash backend)` or `lexical`; a passage before the first heading
  reads `{title} > (start of document)`;
  `      page: {id}`;
  `      {excerpt}`
- No page matches in a workspace that has document pages:
  `No wiki page matching '{query}'.` — a workspace without document pages keeps
  today's `No wiki matching '{query}'.`
- No match: `No document passages matching '{query}'.`
- Passages await embedding, on its own line after the passages:

  ```
  ({a} of {n} passages not embedded -- they match by keyword only; run `cairn wiki import PATH` again with an embedding backend available)
  ```

- Backend unavailable: `(embedding backend unavailable -- keyword matches only)`
- Store missing: `Document search is unavailable: this workspace has no store database yet.`
- Store unreadable: `Document search is unavailable: the store database could not be read ({reason}).`

### `cairn wiki show`
```
{title}
Source: {path}

Contents:
- {heading}
  - {heading}

{document text}
```
A document with no heading prints no `Contents:` block. A page imported as
written adds one line after `Source: {path}`:
`Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted.`
A redacted page prints no such line. Unknown id, on stderr,
exit 1: `Error: no document page with id '{id}'.`

### `cairn wiki remove`
- Removed: `Removed document page '{id}' and its {n} passage(s).`
- Unknown id, on stderr, exit 1: `Error: no document page with id '{id}'.`

### `cairn wiki status`
Printed after the existing report whenever a document page exists:
`Document pages: {p}  passages={n}  awaiting-embedding={a}  imported-as-written={w}`

### MCP `wiki_search`
- Tool description: "Search imported document pages for passages, by meaning and by keyword. Each result names the page id and heading path to read with wiki_read."
- `query` — "Question or keywords."
- `limit` — "Most passages to return."
- `threshold` — "Similarity a passage found by meaning must reach, from 0.0 to 1.0."

Result text:
```
{n} document passages matching '{query}':
1. {title} > {heading path}
   page: {id}
   match: {label}
   {excerpt}
```
`{label}` is `semantic`, `semantic (hash backend)` or `lexical`.

- No match: `No document passages matching '{query}'.`
- Nothing imported: `No document pages are imported in this workspace. Documents are imported from the terminal: cairn wiki import PATH`
- Passages await embedding: `Note: {a} of {n} passages are not embedded and match by keyword only. Importing the documents again from the terminal with an embedding backend available enables search by meaning.`
- Backend unavailable: `Note: the embedding backend is unavailable; these are keyword matches only.`
- Store missing or unreadable: `Note: document search is unavailable: this workspace has no store database yet.` or `Note: document search is unavailable: the store database could not be read ({reason}).`

### MCP `wiki_read`
- Tool description: "Read an imported document page: its table of contents and text, or the text of one section named by its heading path, as wiki_search prints it."
- `page` — "Document page id."
- `section` — "Heading path of one section."

Page:
```
# {title}
Source: {path} ({format}, {n} passages)

Contents:
- {heading}
  - {heading}

{document text}
```
Section:
```
# {title} > {heading path}
Source: {path} ({format})

{section text}
```
A section runs from its heading line to the next heading of the same or a
higher level, its sub-headings included. When two sections share a heading path,
the first one in document order is returned. For a page imported as written,
either answer adds one line after its `Source:` line:
`Imported as written (--no-redact): private blocks and credential-shaped strings are not redacted.`
- Cut at the bound: `[Cut at 16000 characters. Continue with section="{heading path}", section="{heading path}".]`
- Cut when no section begins after the cut: `[Cut at 16000 characters. No further section begins after the cut — read the whole page with: cairn wiki show {page id}.]`
- Unknown page: `No document page found for '{page}'. Use wiki_search to find document pages.`
- Unknown section, listing at most the first 50 heading paths in document
  order: `No section '{section}' in document page '{page}'. Sections: {heading path}, {heading path}, and {k} more`
- Nothing imported: `No document pages are imported in this workspace. Documents are imported from the terminal: cairn wiki import PATH`

### Dashboard — wiki catalog
- Panel subtitle: "Generated wiki pages with their promotion state, and your imported documents."
- Search field label: "Search". Placeholder: "Search pages and documents by title or meaning". Button: "Search".
- Loading: "Searching…"
- Section headings: "Wiki pages" and "Documents ({n})".
- Documents table columns: "Document" and "Source".
- Passage result: link text "{title} > {heading path}" — or "{title} > (start of document)" for text before the first heading; below it the excerpt; below that "{page id} · {label}", the label being `semantic`, `semantic (hash backend)` or `lexical`.
- No documents imported: "No documents imported yet — import some with `cairn wiki import PATH`."
- No passage match: "No document passages match — try other words, or an exact term such as a name or code."
- Passages await embedding: "Keyword matches only — {a} of {n} passages are not embedded. Run `cairn wiki import PATH` again with an embedding backend available to search by meaning."
- Backend unavailable: "Keyword matches only — the embedding backend is unavailable."
- No store database: "Document search is unavailable: this workspace has no store database yet. Import documents with `cairn wiki import PATH`."
- Store unreadable: "Document search is unavailable: the store database could not be read ({reason})."

The Wiki pages section keeps its existing copy: "No wiki pages match the current filters." and "No wiki pages yet — generate some with `cairn wiki generate`." The Documents section is hidden while a repo or state filter narrows the pages and no query is entered. When the wiki manifest cannot be read, the catalog keeps its existing error state alone, as today.

### Dashboard — reading view
- Breadcrumb: "Wiki" / "Documents" / "{title}".
- Provenance line: "Imported from {path} · {format} · {n} passages". A page
  imported as written ends the line with
  " · Imported as written (--no-redact): not redacted".
- Table of contents: navigation landmark "On this page"; below 1100 CSS pixels the disclosure "Contents".
- Matched passage label: "Matched passage".
- Format labels: "Markdown", "PDF", "Word".
- Not found: title "Document not found", text "No imported document exists at this id. Import the file again with `cairn wiki import PATH`.", link "Back to the wiki".
- Unreadable document: title "This document page cannot be read", text "The page file could not be read ({reason}). Import its source file again with `cairn wiki import PATH`."

### Labels & actions
- Every control is a link, the one search field, or the one Search button. The
  dashboard gains no button that writes.

### Validation & errors
- The search field takes any text; a query shorter than two characters lists
  the documents instead of searching passages.
- A usage error on the command line — no path or id, an unknown option, a
  `--limit` below 1, a `--threshold` outside 0.0 to 1.0 — prints the usage line
  and "Error: …" on stderr and exits 2.
- Every error says what failed and the way out: the file and its reason, the
  command to run, or the page id that was not found.

### Destructive confirmations
- None. `cairn wiki remove` acts at once, like `cairn knowledge remove`; the
  dry run is the only preview, and an import never deletes a page.
