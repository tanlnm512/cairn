## Use cairn before grep

For questions about this code, ask the `cairn` MCP server first; one call
usually answers, with `file:line` to cite. Read a file only to confirm a
cited line. The `cairn` skill has the full workflow.

| Question | Call |
|----------|------|
| How does X work, what breaks if I change X, before an edit | `explore("X")`: source of X and its callers, call paths, callers to depth 2 |
| Where is the business rule for X | `explore("<code words from the rule>")`, e.g. `explore("approve refund")`; it matches the words of names, paths and doc comments, not their meaning. The user's own word works too: known business terms are read as code words (`Terms used`) |
| A story, requirement or acceptance criteria to check against the code | `trace_flow(story="<the text as given>")` |

- `explore`'s blast radius names the top callers only; when it counts more,
  or you need deeper hops, call `get_callers(names=[...])` on the callers it named.
- `explore` and `impact_analysis` list the documents and decisions linked to
  the code under `Knowledge`. Asked to link entries, run
  `cairn knowledge suggest` and hand the answer back with `--from FILE`; only
  the user decides what `cairn knowledge review` accepts or drops.
- Story checks: show the numbered steps, the diagram and the verdict per
  criterion. Once the user confirms the flow, record it:
  `record_memory(type="flow", title="<story title>", body="<the story text>")`.
  The `flow-analyst` agent runs the whole check-and-correct loop.
- MCP answers come from the graph as last indexed. Hooks re-index the files
  you edit; after a pull, branch switch or codegen, run `cairn update`.
- No MCP? The CLI answers the same: `cairn search "<question>"`,
  `cairn impact <X>`, `cairn story --file <story.md>`.
