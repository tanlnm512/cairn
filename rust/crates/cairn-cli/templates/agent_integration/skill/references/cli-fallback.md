# Cairn: CLI Fallback

If MCP tools are unavailable, use the `cairn` CLI. Its reads reindex drifted
files before answering (`--no-refresh` skips that):

- `cairn def <symbol>` -- find definition
- `cairn callers <symbol>` -- who calls this; name matches show when nothing precise is found
- `cairn impact <symbol>` -- what breaks if changed (within-repo), and the documents and
  decisions linked to the symbol. On a common name pass a qualified name or
  `--strict` (Golden Rule 6, `references/golden-rules.md`).
- `cairn deps <repo>` -- cross-repo dependency map
- `cairn context <file>` -- linked knowledge and memory for a file
- `cairn search "<question>"` -- one ranked list over code, documents and memories
  (`--scope code|docs|memory`, `--mode keyword`, `--json`; code is matched by words,
  `--mode semantic` is for documents and memories only)
- `cairn story --file story.md [--entry-id <id>] [--json]` -- map a story to its flow and
  report each acceptance criterion as found / NOT FOUND / unclear; `--confirm` stores the
  flow so matching stories answer from it, `--no-cache` searches afresh
- `cairn term add <word> --code <code word> [--alias <word>]` -- once the user agrees, read a
  business word as the code's word in stories; `cairn term list` / `remove`
- `cairn memory record <type> "<title>"` -- capture a learning
- `cairn memory forget <path>` -- permanently delete a memory
- `cairn memory demote <path> --tier raw` -- demote to lower tier
- `cairn memory purge --dry-run` -- purge old archived (CLI-only, dangerous)
- `cairn knowledge import <path>` -- import documents (markdown, PDF, DOCX) and link what they name
- `cairn knowledge related <entry>` -- what an entry is linked to: entries and code
- `cairn knowledge suggest [--from <file>]` -- list likely unlinked pairs, or store suggested links
- `cairn knowledge review [--accept <ids>] [--drop <ids>]` -- list suggested links; accept or
  drop only the ids the user chose
- `cairn knowledge remove <doc_id>` -- delete knowledge doc + embeddings
- `cairn knowledge status <doc_id> <status>` -- update doc_status
- `cairn knowledge workflow add --title "<title>" --step "name::description[::symbol[::file]]"`
  -- record a business flow as ordered steps
- `cairn knowledge workflow trace <ref>` -- follow those steps into the code graph
- `cairn knowledge workflow sync <ref>|--all [--dry-run]` -- re-trace steps from the entry symbol
- `cairn uninstall [--full|--agents-only|--graph-only]` -- full teardown (agents, hooks, graph, binary)
