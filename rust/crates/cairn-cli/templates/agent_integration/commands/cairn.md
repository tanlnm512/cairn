---
description: Show cairn status (graph health, compass coverage, memory tiers, warnings). Use to check the state of the cairn index.
---

# Cairn Status

Run `cairn status` and summarize the output (cross-layer health — no single MCP
tool aggregates this; the CLI is the right surface). Show:
- Graph health (repos, symbols, last updated)
- Compass coverage (modules covered vs gaps)
- Memory distribution (by tier)
- Any warnings or issues

For a quick read of the knowledge layers: `cairn memory digest` for the top
tribal memories; over MCP, `search("<area>", scope="memory", tier="tribal")`
for one area's tribal memories and `get_compass(module)` to spot-check
compass coverage of a specific module.

If any layer looks stale, suggest remediation commands (all CLI — bulk mutations):
- `cairn build` if graph is empty/corrupt
- `cairn compass gaps` then `cairn compass generate <module>` for missing compass
- `cairn compass flow-gaps` then `cairn compass flow <entry> --as-workflow` for missing flow docs
- `cairn memory batch-critic` if drafts are piling up
