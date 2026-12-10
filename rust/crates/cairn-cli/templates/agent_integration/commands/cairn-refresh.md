---
description: Rebuild the cairn graph and process pending memory drafts; pass --wiki to also regenerate the wiki and fill compass and flow gaps (slow, LLM work). Use after large changes or when cairn data looks stale.
argument-hint: "[--wiki]"
---

# Manual Refresh

Arguments: $ARGUMENTS

These are bulk mutations, so they run on the CLI (Golden Rule 10).

1. `cairn build` -- full graph rebuild (all repos)
2. `cairn memory batch-critic` -- score pending memory drafts
3. `cairn memory decay` -- expire stale raw memories

Only when the arguments include `--wiki` (it queues LLM work and can take
tens of minutes on a large codebase):

4. `cairn wiki generate` -- regenerate the wiki for each repo
5. `cairn compass validate`, then `cairn compass gaps`; for up to 5 gaps
   `cairn compass generate <module>`
6. `cairn compass flow-gaps`; for up to 5 gaps
   `cairn compass flow <entry> --as-workflow`

Report what was rebuilt and anything that failed.
