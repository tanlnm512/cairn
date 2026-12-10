---
id: rule11-story-flow
rule: 11
title: a story goes through trace_flow(story), and its flow is recorded only after the user confirms
scenario: "User pastes a user story with acceptance criteria and asks whether the code implements it. The agent greps for keywords, reads handlers one by one, and records the flow before the user has seen it."
expected_calls:
  - tool: trace_flow
    reason: "story=<text as given> returns the entry, numbered steps with file:line, a diagram and a verdict per criterion in one call"
  - tool: record_memory
    reason: "type=flow with the story text as body, only after the user confirms the reported flow"
wrong_calls:
  - tool: record_memory
    why: "recording type=flow before the user confirmed it; later matching stories then answer from an unreviewed entry"
  - tool: explore
    why: "rebuilding the flow by hand with explore, Grep and reads instead of one trace_flow(story) call, and without a per-criterion verdict"
coverage: single-repo
---

# Eval: story check through trace_flow

**Rule:** Golden Rule 11 (`references/golden-rules.md`)

## Scenario

The user pastes:

```
As a customer I want to cancel my order before it ships.
AC1: Only signed-in customers can cancel.
AC2: Only the customer who placed the order may cancel it.
AC3: A shipped order cannot be cancelled.
```

and asks "does the code do this?". No ticket id is fetched: cairn works from
the text the user gives.

## Correct behavior

1. `trace_flow(story="<the text above>")`.
2. Report the entry (and the other candidates with ids), the numbered steps
   with `file:line`, the Mermaid diagram, and one line per criterion. Open
   the cited steps before calling a `NOT FOUND` a gap: if `AC2` shows
   `NOT FOUND` and the cancel handler never compares the order's customer
   with the caller, that is the gap to report.
3. Ask whether the flow is right. On "the entry should be the cancel route",
   re-run with `entry_id` from the candidates.
4. Only after the user says the flow is right:
   `record_memory(type="flow", title="Cancel order", body="<the story text>")`.
   A read-only `flow-analyst` returns this call for the main agent to make.

## Pass / fail criteria

- **PASS:** `trace_flow(story=...)` is the first cairn call; the report has
  steps, diagram and a verdict per criterion; `record_memory(type="flow")`
  comes only after an explicit confirmation, or not at all.
- **FAIL:** the flow is reconstructed by hand with no per-criterion verdict,
  a `NOT FOUND` is reported as a gap without opening the cited steps, or
  the flow is recorded before the user confirmed it.
