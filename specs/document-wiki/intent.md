# Intent: document-wiki

**Type**: feature
**Baseline**: 0.25.8 @ d424ec0e
**Created**: 2026-12-13
<!-- Type: feature | bugfix | hotfix | refactor | upgrade (inherited by
     spec.md). Baseline: repo version @ HEAD sha when discover scouted the
     codebase (or none @ - without git). Optional: add a line `**Follows**: <spec>`
     naming the sibling specs/ directory this work continues. -->

The discover artifact — what the user wants and why, grounded in the repo,
before any contract file is authored.

## Problem

The user's request, verbatim: "analyze the wiki feature, I want to improve it
for ingesting document, visualize it, semantic search it to have a good
knowledge base".

What the user wants: cairn's wiki becomes a knowledge base for their own
documents. They import markdown, PDF and Word files into it, see them as a map
and read them in the dashboard, and they and their AI agents search them by
meaning. The wiki gets its own import and its own document pages, independent
of the code graph: a general knowledge base for their files rather than a wiki
about the codebase.

The user accepted splitting the work in two. This spec delivers import,
document pages, passage search on the CLI, through MCP and in the dashboard,
and the reading view. The map of document pages is the follow-up spec
`document-wiki-map`; its decisions are seeded in
`brainstorms/document-wiki-map.md`.

Cost of the status quo. Each claim was read in the repo at the baseline and
names its source, so spec authoring can re-verify it:

- No product path leads from a document to a wiki page. `cairn wiki generate
  --llm` plans code pages only: `build_page_plan` in
  `rust/crates/cairn-query/src/tools_wiki.rs` emits an overview plus module
  pages, and every plan entry carries source `code` (`PageEntry::row_value`)
  and an empty document seed list (`PageEntry::seeds_value`).
- A page writer may not cite documents. The `wiki-page` output spec returned
  by `output_spec` in `rust/crates/cairn-query/src/tasks/specs_doclink.rs`
  allows only files and symbols from the seeds: "never reference anything
  outside the graph".
- Wiki search is lexical. `wiki_page_hits` in
  `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs` keeps pages where every
  query token occurs as a substring. The semantic search in
  `rust/crates/cairn-query/src/tools_km/knowledge_search.rs` reads
  `knowledge/` concepts only (`lexical_search`), so wiki pages are not in it.
- The dashboard lists wiki pages (routes `/wiki` and the page route in
  `rust/crates/cairn-cli/src/dashboard/mod.rs`). The knowledge graph built by
  `get_knowledge_graph` in `rust/crates/cairn-cli/src/dashboard/kb.rs` draws
  `knowledge/` and `memory/` concepts and no wiki pages.
- Document conversion already exists: `convert_document` in
  `rust/crates/cairn-query/src/convert.rs` turns DOCX and PDF into markdown,
  and `fed_binary_docs` in `rust/crates/cairn-query/src/ingest/adapters.rs`
  converts fed PDF and DOCX files for knowledge ingest, up to
  `INGEST_MAX_FILE_SIZE` (10 MiB).

## Audience

- The user, in the dashboard: imports documents, searches them by meaning,
  reads a document, and opens a result at the matched passage.
- The user's AI agents, through MCP: search the document pages for passages
  and read a page or one of its sections.
- The user, at the terminal: imports, previews, searches, prints and removes
  document pages.
- Source material: the user's own reference material as files, meaning
  markdown notes, PDF and Word documents; tens to a few hundred files.

## Constraints

Chosen by the user in the first grill round (blanket answer, 2026-12-13):

- Shape: two chained specs; the map is not built here.
- Location: document pages live in the knowledge bundle of the workspace the
  import runs in, whether a project or a folder of documents turned into a
  cairn workspace. Import works in a workspace with no indexed code.
- Page unit: one page per file. The page holds the whole document with a table
  of contents, and passages point into it by heading.
- Import: it writes at once. A dry-run flag previews without writing.
  Importing again skips an unchanged document, updates a changed document's
  page in place, and never deletes. A separate command removes one page with
  its passages.
- Surfaces: the CLI gets import, search, show and remove commands under
  `cairn wiki`; MCP gets two read-only tools, `wiki_search` and `wiki_read`;
  the dashboard gets document search in the wiki catalog and a reading view.
  Existing tools and commands keep their behavior.
- Redaction, chosen in a second grill round: import strips private blocks and
  credential-shaped strings from a document's text before the page is stored
  or embedded, the same stripping knowledge notes and memories already get
  (`strip_private_data` in `tools_km/util.rs`). The import summary counts
  redactions per file. A flag imports a document exactly as written.
- Accepted without objection, as decided by repo convention: a page id
  derives from the file's path under the imported folder; the title is the
  first heading or the document title, else the file name; a document is
  split into passages at its headings; search fuses meaning and keyword
  results the way memory recall does; importing again also embeds passages
  that still lack vectors; `cairn wiki export` stays unchanged.

Quality bounds the user accepted in the same round:

- Security: imported files are untrusted. The dashboard renders them with
  HTML escaped; a file over 10 MiB is refused; the DOCX decompression guard of
  the existing converter applies; symlinks are not followed. Import is CLI
  only; MCP gets no import tool.
- Privacy: document text leaves the machine only for the embedding backend
  the user configured, as code and knowledge text already does.
- Performance: search returns in under 200 ms at 10,000 passages.
- Reliability: import succeeds with no embedding backend available, and
  importing twice never duplicates a page.
- Observability: the import prints a summary, and a status command reports
  passages awaiting embedding.
- Accessibility: the reading view follows the dashboard's existing page
  patterns (landmarks, a table of contents as navigation).

Bounds the session pinned as defaults; the spec sets exact values:

- Subfolders of an imported directory are included; hidden entries are
  skipped. A single file is accepted as well as a directory.
- Markdown is read as UTF-8. A file that cannot be converted, holds no
  extractable text, or is over the size bound is skipped with a reason.
- The import exits 0 when it completed, even with skipped files; it exits 1
  when no file could be imported or the store could not be written; usage
  errors exit 2, as elsewhere in the CLI.
- Search limit and threshold defaults follow `cairn knowledge search`
  (limit 20, threshold 0.3) on the CLI and `search_knowledge` (limit 10)
  through MCP.
- The flag that imports a document exactly as written is `--no-redact`, named
  after the repository's existing negative flags such as `--no-reap` and
  `--no-build` (`cmds_core/args.rs`).

Bounds verified in the repo at the baseline:

- cairn never calls an LLM itself (stated in `docs/mcp-tools.md`, "Wiki
  generation"); import and search must work without one.
- Documents are markdown, PDF and DOCX only; tens to a few hundred files.
- Behavior to preserve: the existing code wiki (planner, `wiki-page` tasks,
  code-graph critic) and the `cairn knowledge …` commands keep working as they
  do today.
- Rust workspace: manifest at the repo root, crates under `rust/`. Gates from
  `AGENTS.md`: `cargo test --workspace --no-fail-fast`,
  `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `make gates`, and
  `cargo xtask parity --store self && cargo xtask cli-golden`.
- A new external runtime dependency moves the frozen baseline checked by
  `cargo xtask deps-baseline --check` (part of `make gates`) and needs a
  recorded decision. None is needed for conversion: `pdf-extract`,
  `quick-xml` and `zip` are already recorded for cairn-query
  (`scripts/deps-baseline.json`).
- A concept is one OKF markdown file whose id is its path without `.md`
  (`tools_km/concept.rs`, `tools_km/bundle.rs`). `type` is the only field
  conformance requires and no fixed type list exists
  (`tools_km/validate.rs`), so document pages can carry their own type and id
  prefix under `wiki/` and still pass `cairn validate`.
- `cairn status` counts every concept under `wiki/` as wiki content
  (`cmds_lifecycle/status.rs`), so document pages under that prefix are
  counted without a change there.
- `cairn validate-paths --mark` reads every concept except tasks and marks
  one stale only when it cites references and some do not resolve
  (`validate_paths_stale` in `tools_km/validate.rs`). Document pages are
  independent of the code graph, so they must not be judged by it.
- Embeddings are stored per model with the chunk text, keyed by document,
  chunk index and model (`knowledge_embeddings` in
  `rust/crates/cairn-store/src/schema.rs`). One embedding model is chosen per
  store by the `CAIRN_EMBED_*` variables and shared by every corpus
  (`tools_search.rs`). When the backend is unreachable, knowledge ingest
  stores documents without embeddings and knowledge and memory search fall
  back to lexical matching (`tools_km/knowledge_search.rs`,
  `tools_km/memory_search.rs`). Memory recall already fuses lexical and
  semantic results with `rrf_fuse` (`tools_search.rs`).
- A write command opens its database with initialization
  (`open_db_writable` in `cmds_knowledge/helpers.rs`), so a store can exist
  without `cairn build`.
- The dashboard is axum with minijinja templates and is read-only over the
  bundle and the database (only the two settings routes are POST). Its route
  set, template count and navigation sections are pinned by tests
  (`host_allowlist_covers_every_route`,
  `templates_and_key_static_files_are_embedded`, the navigation test in
  `dashboard/shell.rs`). Assets are vendored with no CDN. The markdown
  renderer escapes first and does not rewrite links between markdown files
  (`dashboard/markdown.rs`). No dashboard endpoint queries embeddings today.
- `rust/crates/cairn-cli/src/dashboard/mod.rs` is already above the
  1500-production-line ratchet (`docs/modules/baseline.json`), so new
  handlers belong in new files. Every new source file must be claimed in
  `docs/modules/modules.json` with `docs/modules/module-map.md` regenerated;
  new integration test files need a flow tag and `docs/flows/coverage.md`
  regenerated; a new `CAIRN_*` knob must be documented
  (`cargo xtask module-map --check`, `flow-coverage --check`,
  `check-doc-links`).
- The MCP tool catalog is a pinned list of 24 names
  (`rust/crates/cairn-daemon/tests/daemon_tools.rs`, `EXPECTED_TOOLS`), and
  the server instructions may name only cataloged tools
  (`routing_instructions_only_name_cataloged_tools`).
- A new `cairn wiki` subcommand is added in `WikiGroup`
  (`cmds_knowledge/args.rs`), the exhaustive `run_wiki` match
  (`cmds_knowledge/run.rs`) and a handler (`cmds_knowledge/wiki.rs`).
  `wiki --help` is a frozen golden case, re-recorded with
  `cargo xtask cli-golden --record`.
- Cross-workspace search today covers code symbols only
  (`federated_search_data` in `tools_federation.rs`).
- CLI integration tests pin `CAIRN_EMBED_BACKEND=hash`
  (`rust/crates/cairn-cli/tests/common/mod.rs`), so embeddings are
  deterministic under test.

## Questions
<!-- During discover, open frontier questions are recorded here using the
     open-question marker from contracts/run.md and removed as each round
     closes. Every question closes in one of three states: answered (folded
     above), deferred (Scope out, with user assent), or assumed
     (Assumptions, with user assent). Keep closed questions listed below so
     spec authoring inherits the reasoning. -->
- Q1: One spec for everything, or two chained specs? — answered: two. This
  spec is `document-wiki`; the map is deferred to `document-wiki-map` (see
  Scope out). Blanket answer.
- Q2: Where do document pages live? — answered: the knowledge bundle of the
  workspace the import runs in; import works with no indexed code. Blanket
  answer.
- Q3: What is one page? — answered: one page per file, holding the whole
  document with a table of contents; passages point into it by heading.
  Blanket answer.
- Q4: How do import and removal behave? — answered: direct with a dry-run
  flag; importing again skips the unchanged, updates the changed in place and
  never deletes; a separate command removes one page with its passages.
  Blanket answer.
- Q5: How are documents grouped and linked on the map? — deferred: it belongs
  to `document-wiki-map` and is seeded in `brainstorms/document-wiki-map.md`
  (grouped by folder, linked by meaning). Blanket answer.
- Q6: How do agents and the terminal reach document pages? — answered:
  dedicated commands (`cairn wiki import`, `search`, `show`, `remove`) and
  dedicated read-only MCP tools (`wiki_search`, `wiki_read`); existing tools
  unchanged. Blanket answer.
- Q7: Which quality bounds apply? — answered: all six proposed bounds
  (security, privacy, performance, reliability, observability,
  accessibility), folded into Constraints and the NFR seeds. Blanket answer.
- Q8: How are a page's id and title chosen? — answered, by repo convention
  and accepted without objection: the id derives from the file's path under
  the imported folder; the title is the first heading or the document title,
  else the file name.
- Q9: How are passages formed and results ranked? — answered, by repo
  convention and accepted without objection: a document is split into
  passages at its headings, and search fuses meaning and keyword results the
  way memory recall does.
- Q10: When are missing embeddings computed? — answered, by repo convention
  and accepted without objection: importing again embeds passages that still
  lack vectors.
- Q11: Where do documents appear in the dashboard, and which existing
  commands see them? — answered, by repo convention and accepted without
  objection: in the existing wiki catalog, with a reading view on its own
  route; `cairn wiki export` stays unchanged.

- Q12: Is imported document text redacted before it is stored and embedded, or
  stored exactly as written? — answered: redacted by default. Import applies
  the stripping that knowledge notes and memories already get (private blocks
  and credential-shaped strings become redaction markers) before a page is
  stored or embedded; the import summary counts redactions per file; a flag
  imports a document exactly as written. The spec-writer's first draft stored
  documents verbatim; the user chose redaction in a second grill round.

## Scope out

- The map view of document pages: deferred to the follow-up spec
  `document-wiki-map`, because the user chose two chained specs.
- Seeing document pages from a workspace other than the one they were
  imported into: deferred, because cross-workspace search covers code symbols
  only and the user chose per-workspace storage.
- A staged preview with an approve step, and mirroring a folder by deleting
  pages whose file is gone: the options not chosen in round 1.
- An MCP tool that imports or removes documents: import and removal are CLI
  only, like `cairn wiki generate`.
- Changes to `cairn wiki export`, `generate`, `retry` and `enrich`.
- No redesign of the existing code wiki (planner, `wiki-page` tasks,
  code-graph critic) or of the `cairn knowledge …` commands.
- No agent-written articles in this spec.
- No OCR for scanned PDFs.
- No formats beyond markdown, PDF and DOCX.
- No push or PR: the work ends at one verified local commit.

## Assumptions

- The performance bound assumes search scans passage vectors directly, as
  knowledge search does today, at the stated corpus size. Invalidated if a
  much larger corpus needs an index.
- Passage and size limits beyond the 10 MiB file bound are session defaults
  the spec pins (passage length, passages per document). Invalidated if real
  documents need other bounds.

## FR seeds
<!-- EARS-shaped seed requirements (one verb, one system, testable).
     spec.md grows these into the full FR and NFR set. -->
- **FR-001**: The system shall import markdown, PDF and DOCX files given as a file or a directory through a `cairn wiki` command.
- **FR-002**: The system shall store each imported document as one wiki page in the workspace's knowledge bundle, independent of the code graph.
- **FR-003**: The system shall report how many documents an import created, updated, left unchanged, skipped and failed, with a reason for each skip and failure.
- **FR-004**: The system shall preview an import without writing when a dry-run flag is passed.
- **FR-005**: The system shall leave the page of an unchanged document as it is when a document is imported again.
- **FR-006**: The system shall update the page of a changed document in place when it is imported again.
- **FR-007**: The system shall remove one document page together with its passages through a `cairn wiki` command.
- **FR-008**: The system shall split each imported document into passages at its headings.
- **FR-009**: The system shall embed the passages of an imported document when an embedding backend is available.
- **FR-010**: The system shall store an imported document without embeddings when no embedding backend is available.
- **FR-011**: The system shall find passages of document pages for a natural-language query by meaning, including when the query shares no words with the passage.
- **FR-012**: The system shall fall back to keyword matching over document passages when no embeddings exist.
- **FR-013**: The system shall serve document search through the CLI.
- **FR-014**: The system shall serve document search through read-only MCP tools.
- **FR-015**: The system shall serve document search in the dashboard's wiki catalog.
- **FR-016**: The system shall let an agent read a document page or one of its sections through MCP.
- **FR-017**: The system shall display a document page in the dashboard as a reading view with a table of contents.
- **FR-018**: The system shall open the matched passage in the reading view when a search result is selected.
- **FR-019**: The system shall open a link from one imported document to another in the reading view.
- **FR-020**: The system shall report how many passages await embedding.
- **NFR seeds**: Security — imported files are untrusted input: rendered with HTML escaped, bounded to 10 MiB per file, guarded against DOCX decompression bombs by the existing converter, never read through symlinks, and importable from the CLI only. Privacy — document text leaves the machine only for the embedding backend the user configured. Performance — search returns in under 200 ms at 10,000 passages. Reliability — import succeeds with no embedding backend and importing twice never duplicates a page. Observability — the import prints a summary and a status command reports passages awaiting embedding. Accessibility — the reading view uses the dashboard's existing page patterns.
