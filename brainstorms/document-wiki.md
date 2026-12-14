# Idea brief: document-wiki

**Source**: brief-me, 2026-12-13
<!-- Written by brief-me or ideate for spec-factory's discover station, which seeds
     specs/<name>/intent.md from it and grounds every claim before trusting
     it. Headings mirror spec-factory templates/intent.md. -->

## Problem

The user's request, verbatim: "analyze the wiki feature, I want to improve it for
ingesting document, visualize it, semantic search it to have a good knowledge base".

The user wants cairn's wiki to become a knowledge base for their own documents:
they import markdown, PDF and Word files into it, see them as a map and read them
in the dashboard, and they and their AI agents can search them by meaning. The wiki
gets its own import and its own document pages, independent of the code graph.

Cost of the status quo (scouted in the repo at 0.25.8 @ d424ec0e; re-verify before
trusting):

- No product path leads from a document to a wiki page. `cairn wiki generate --llm`
  plans code pages only: `build_page_plan` in
  `rust/crates/cairn-query/src/tools_wiki.rs` emits an overview plus module pages,
  and every plan entry carries `"source": "code"` (`PageEntry::row_value`) and an
  empty document seed list (`PageEntry::seeds_value`).
- A page writer may not cite documents. The `wiki-page` output spec returned by
  `output_spec` in `rust/crates/cairn-query/src/tasks/specs_doclink.rs` allows only
  files and symbols from the seeds: "never reference anything outside the graph".
- Wiki search is lexical. `wiki_page_hits` in
  `rust/crates/cairn-cli/src/cmds_knowledge/wiki.rs` keeps pages where every query
  token occurs as a substring. The semantic search in
  `rust/crates/cairn-query/src/tools_km/knowledge_search.rs` reads `knowledge/`
  concepts only (`lexical_search`), so wiki pages are not in it.
- The dashboard lists wiki pages (`/wiki` and `/wiki/{repo}/{page_id}` in
  `rust/crates/cairn-cli/src/dashboard/mod.rs`). The knowledge graph built by
  `get_knowledge_graph` in `rust/crates/cairn-cli/src/dashboard/kb.rs` draws
  `knowledge/` and `memory/` concepts and no wiki pages.
- Document conversion already exists: `convert_document` in
  `rust/crates/cairn-query/src/convert.rs` turns `.docx` and `.pdf` into markdown,
  and `fed_binary_docs` in `rust/crates/cairn-query/src/ingest/adapters.rs` converts
  fed `.pdf` and `.docx` files for knowledge ingest, up to `INGEST_MAX_FILE_SIZE`
  (10 MiB).

## Audience

- The user, in the dashboard: imports documents, browses the map, reads a document,
  searches, and opens a result at the matched passage.
- The user's AI agents, through MCP: read and search the same document pages.
- Source material: the user's own reference material as files, meaning markdown
  notes, PDF and Word documents; tens to a few hundred files.

## Constraints

- cairn never calls an LLM itself (stated in `docs/mcp-tools.md`, "Wiki generation");
  import and search must work without one.
- Rust workspace: manifest at the repo root, crates under `rust/`. Gates from
  `AGENTS.md`: `cargo test --workspace --no-fail-fast`, `cargo fmt --all -- --check`,
  `cargo clippy --workspace --all-targets -- -D warnings`, `make gates`, and
  `cargo xtask parity --store self && cargo xtask cli-golden`.
- A new external runtime dependency moves the frozen baseline checked by
  `cargo xtask deps-baseline --check` (part of `make gates`): ask the user first.
- Documents are untrusted input: render them with HTML escaped, and bound the import
  size (the existing converter refuses files over 10 MiB).
- Documents are markdown, PDF and DOCX only; tens to a few hundred files.
- Behavior to preserve: the existing code wiki (planner, `wiki-page` tasks,
  code-graph critic) and the `cairn knowledge …` commands keep working as they do
  today.

## Scope out

- No redesign of the existing code wiki (planner, `wiki-page` tasks, code-graph
  critic) or of the `cairn knowledge …` commands.
- No agent-written articles in this spec.
- No OCR for scanned PDFs.
- No formats beyond `.md`, `.pdf`, `.docx`.
- No push or PR: the work ends at one verified local commit.

## Assumptions

- Import creates pages directly: a document is converted and stored, with no agent
  in the loop. Invalidated if the user expects agent-written articles.
- Search works on passages inside documents, and falls back to keyword matching when
  the embedding server is down. Invalidated if whole-document results are enough.
- The same search is on the CLI too, as every other layer has a CLI equivalent.
  Invalidated if MCP and the dashboard are enough.
- Left for the discover grill, by the user's choice: what re-importing a changed
  file does, how a "topic" is derived for map links, and where document pages live
  (the workspace store, or a store of their own).

## FR seeds

- **FR-001**: The system shall import markdown, PDF and DOCX files from a directory through a `cairn wiki` command.
- **FR-002**: The system shall store each imported document as a wiki page that does not depend on the code graph.
- **FR-003**: The system shall report the number of document pages an import created.
- **FR-004**: The system shall display imported document pages as an interactive map in the dashboard.
- **FR-005**: The system shall link two document pages on the map when one references the other or when they share a topic.
- **FR-006**: The system shall open a document page in a reading view when its map node is selected.
- **FR-007**: The system shall find passages of document pages for a natural-language query by meaning, including when the query shares no words with the passage.
- **FR-008**: The system shall serve document search through MCP and the dashboard.
- **FR-009**: The system shall open the matched passage in the reading view when a search result is selected.
