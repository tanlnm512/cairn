---
description: Capture what this session learned as cairn memories (decisions, patterns, mistakes, workarounds). Use when work is done and something is worth keeping.
---

# Post-Work Knowledge Capture

Hooks already re-index edited files. If files changed another way this
session (a pull, a branch switch, codegen), run `cairn update` first.

1. Look at what was done: files changed, decisions made, errors and gotchas
   hit.
2. For each learning worth keeping, call
   `record_memory(type, title, body, confidence)` with type `decision`,
   `pattern`, `mistake` or `workaround`. Put the key symbol name in the
   title, since `recall_memory` matches titles and symbols first. Good:
   "ApiFactory uses per-flavor base URLs". Bad: "we changed how URLs work".
3. Skip it when nothing non-obvious was learned.

Report what was recorded.
