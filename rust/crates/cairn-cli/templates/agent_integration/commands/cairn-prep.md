---
description: Load cairn context before editing a symbol with one explore call, widening to its callers only for contract changes. Use before a non-trivial edit.
argument-hint: <symbol or file-path>
---

# Pre-Work Context Loading

Before editing: $ARGUMENTS

1. `explore(query="<symbol>")` -- source, callers and callees, call paths
   and a depth-2 blast radius in one call. For a file, pass the main symbol
   it defines or the one you will change; `explore` matches the words of
   names, paths and doc comments.
2. Only if the edit changes a public signature or contract (parameters,
   return type, thrown errors, a route, a payload, a stored format) and the
   blast radius counts more callers than it names:
   `get_callers(names=[...])` on the named callers, hop by hop.
   `impact_analysis("<symbol>")` adds the count per depth, the affected
   tests and a `Cross-repo:` line; `cross_repo_deps("<repo>")` only when
   the workspace indexes several repos. For a common name (`get`, `create`,
   `onCreate`) run `cairn impact <symbol> --guard` instead.

Without MCP: `cairn search "$ARGUMENTS"`, `cairn impact <symbol>`.

Give the user a short brief: where the code lives (`file:line`), what calls
it, what a change would break, and which linked documents or decisions (the
`Knowledge` part) apply.
