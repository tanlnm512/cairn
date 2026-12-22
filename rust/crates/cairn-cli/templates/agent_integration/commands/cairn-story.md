---
description: Check a user story or requirement against the code with cairn - entry point, numbered steps, diagram and a gap per acceptance criterion. Pass the story text or a file path.
argument-hint: <story text or path to a story file>
---

# Story Check

Story: $ARGUMENTS

If that names a file, read it and use its text; otherwise use the text as
given. Cairn never fetches tickets: when only a ticket id was given, ask the
user to paste the story.

Delegate to the `flow-analyst` agent with the story text when it is
available; otherwise run the loop yourself:

1. `trace_flow(story="<story text>")` (CLI: `cairn story --file <path>`).
2. Report the entry and why it was picked, the numbered steps with
   `file:line` links, the Mermaid diagram, and one line per acceptance
   criterion: found (with the evidence line), NOT FOUND, or unclear. Open
   the cited steps before calling a NOT FOUND a gap.
3. For `Words not in the code` that clearly name something the code calls
   differently, propose the match; only after the user agrees run
   `cairn term add <word> --code <code word>` and re-run the story.
4. Ask whether the flow is right. Re-run on corrections: another entry point
   → `entry` or `entry_id` from the candidates; extra context → add it to
   the story text; steps to leave out → drop them from the report.
5. Only when the user confirms, record the flow:
   `record_memory(type="flow", title="<story title>", body="<story text as traced>", entry_id="<id when not the top entry>")`
   (CLI: `cairn story --file <path> --confirm`). The flow becomes the
   `cairn-flow-<slug>` skill; `cairn story --recheck <slug>` later reports
   drift and new gaps against the stored story.
