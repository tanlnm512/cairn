# Idea brief: document-wiki-map

**Source**: spec-factory discover grill of document-wiki, 2026-12-13
<!-- Written by brief-me or ideate for spec-factory's discover station, which seeds
     specs/<name>/intent.md from it and grounds every claim before trusting
     it. Headings mirror spec-factory templates/intent.md. -->

## Problem

The user wants to see their document knowledge base as a map, in their words:
"visualize it". After `document-wiki` lands, documents can be imported,
searched and read, but only listed.

The user chose in the first grill round of `document-wiki` (blanket answer,
2026-12-13) to split the map into this spec. That round also settled the map's
design, so this spec's grill starts from settled answers:

- Map and reader: an interactive map of the collection with documents as
  nodes, plus the reading view that `document-wiki` builds, which a node opens.
- Grouped by folder, linked by meaning: a topic is the folder a file was
  imported from, and the map groups by it. Links join the documents closest in
  meaning, using the search embeddings, plus explicit references between
  imported documents when they exist.
- Accessibility bound the user accepted: a keyboard-reachable list of the same
  documents sits beside the map.

Cost of the status quo, as scouted in `document-wiki` (re-verify before
trusting):

- The dashboard has no map of wiki pages. `get_knowledge_graph` in
  `rust/crates/cairn-cli/src/dashboard/kb.rs` draws `knowledge/` and
  `memory/` concepts and no wiki pages.
- The knowledge graph view uses vendored vis-network
  (`rust/crates/cairn-cli/dashboard-assets/static/vis-network.min.js`,
  `graph-shared.js`, `knowledge-graph.js`) with an inspect panel. It has no
  keyboard navigation and no list alternative to the canvas.
- The dashboard's route set, template count and navigation sections are pinned
  by tests, and its router file is above the repository's 1500-line ratchet.

## Audience

- The user, in the dashboard: sees the shape of the collection, navigates it
  by folder and by related documents, and opens a document in the reading
  view.
- Not agents: the map has no MCP or CLI surface in this spec.

## Constraints

- This spec follows `document-wiki`: its intent carries the follow line, and
  it needs that spec's document pages, passage embeddings, document links and
  reading view route.
- Same repository gates as `document-wiki`: new handlers in new files, every
  new source file claimed in `docs/modules/modules.json`, the route,
  template and navigation pins updated, integration tests tagged for flow
  coverage.
- vis-network is already vendored; no new dependency.
- The dashboard stays read-only.

## Scope out

- Editing or reorganizing documents from the dashboard (moving, renaming,
  deleting).
- Automatic clusters with generated topic names (the "meaning only" option
  the user did not choose).
- Tags as the only source of links (the "folders and tags only" option the
  user did not choose).
- A map spanning more than one workspace.
- No push or PR: the work ends at one verified local commit.

## Assumptions

- "Nearest in meaning" is computed from the passage embeddings of
  `document-wiki`, a few neighbors per document above a similarity floor that
  the spec pins. Invalidated if real collections produce too many or too few
  links; pages without embeddings are then linked only by references, and the
  map says so.

## FR seeds

- **FR-001**: The system shall display imported document pages as an interactive map in the dashboard.
- **FR-002**: The system shall group document pages on the map by the folder each was imported from.
- **FR-003**: The system shall link two document pages on the map when they are among each other's nearest in meaning.
- **FR-004**: The system shall link two document pages on the map when one references the other.
- **FR-005**: The system shall open a document page in the reading view when its map node is selected.
- **FR-006**: The system shall offer a keyboard-reachable list of the same document pages beside the map.
