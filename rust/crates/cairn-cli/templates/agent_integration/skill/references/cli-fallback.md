# Cairn: CLI Fallback

If MCP tools are unavailable, use the `cairn` CLI. Its reads reindex drifted
files before answering (`--no-refresh` skips that):

- `cairn def <symbol>` -- find definition
- `cairn callers <symbol>` -- who calls this
- `cairn impact <symbol>` -- what breaks if changed (within-repo), and the documents and
  decisions linked to the symbol. See Golden
  Rule 6 (`references/golden-rules.md`) before running this on a common name
  -- prefer `cairn impact <symbol> --guard` there.
- `cairn deps <repo>` -- cross-repo dependency map
- `cairn context <file>` -- load context for a file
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
- `cairn compass flow <entry> [--as-workflow] [--max-steps N] [--use-llm] [--dry-run]` -- trace a
  business flow's call chain and generate a flow compass (+ optional workflow)
- `cairn compass flow-gaps [--min-edges 5] [--generate] [--limit N]` -- find undocumented
  business flows; `--generate` batch-generates flow compasses (no workflows — use
  `cairn compass flow --as-workflow` per flow for that)
- `cairn uninstall [--full|--agents-only|--graph-only]` -- full teardown (agents, hooks, graph, binary)
