---
description: Show cairn status (graph health, documents, memory tiers, warnings). Use to check the state of the cairn index.
---

# Cairn Status

Run `cairn status` and summarize the output (cross-layer health — no single MCP
tool aggregates this; the CLI is the right surface). Show:
- Graph health (repos, symbols, last updated)
- Imported documents (pages)
- Memory distribution (by tier)
- Any warnings or issues

For a quick read of the knowledge layers: `cairn memory digest` for the top
tribal memories; over MCP, `search("<area>", scope="memory", tier="tribal")`
for one area's tribal memories.

If any layer looks stale, suggest remediation commands (all CLI — bulk mutations):
- `cairn index` if graph is empty/corrupt
- `cairn memory batch-critic` if drafts are piling up
