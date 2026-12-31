---
description: Rebuild the cairn graph and process pending memory drafts. Use after large changes or when cairn data looks stale.
---

# Manual Refresh

These are bulk mutations, so they run on the CLI (Golden Rule 10).

1. `cairn index` -- full graph rebuild (all repos)
2. `cairn memory batch-critic` -- score pending memory drafts
3. `cairn memory decay` -- expire stale raw memories

Report what was rebuilt and anything that failed.
