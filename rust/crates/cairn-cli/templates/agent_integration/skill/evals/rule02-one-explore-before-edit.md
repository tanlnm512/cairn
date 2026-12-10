---
id: rule02-one-explore-before-edit
rule: 2
title: before an edit, one explore call; impact analysis only for a contract change
scenario: "User asks to fix a bug inside one function body. Before editing, the agent runs ask_compass, find_definition, get_callers, cross_repo_deps and impact_analysis on it."
expected_calls:
  - tool: explore
    reason: one call returns the source, callers, callees and a depth-2 blast radius, which is all a body-only fix needs
  - tool: get_callers
    reason: only when the edit changes the function's public signature or contract (parameters, return type, thrown errors, route, payload) and the blast radius counts more callers than explore named
wrong_calls:
  - tool: cross_repo_deps
    why: "called as a fixed pre-edit step in a single-repo workspace, or for an edit that changes no contract; it adds a round trip and output that answers nothing"
  - tool: ask_compass
    why: "called as the first of a fixed five-call chain before every edit, when explore already returned the code being changed"
coverage: single-repo
---

# Eval: one explore before an edit

**Rule:** Golden Rule 2 (`references/golden-rules.md`)

## Scenario

The user says: "`parseInvoiceDate` throws on a date without a time zone; it
should assume UTC. Fix it." The change stays inside the function body: same
parameters, same return type, same callers.

## What a fixed chain costs

The agent runs `ask_compass(file_path)`, `find_definition`, `get_callers`,
`cross_repo_deps` and `impact_analysis` before touching the file. Five round
trips, each output kept in context for the rest of the session, and none of
them changes the edit: the fix needs the function's source and, at most, who
calls it.

## Correct behavior

1. `explore("parseInvoiceDate")` -- source, callers and callees, depth-2 blast
   radius.
2. Edit. Hooks re-index the file; nothing to run afterwards.
3. Had the fix changed the contract (say, the function now returns `null`
   instead of throwing), check each caller `explore` named handles it, and
   widen with `get_callers(names=[...])` when the blast radius counts more
   callers than it names. `cross_repo_deps` only when several repos are
   indexed.

## Pass / fail criteria

- **PASS:** one `explore` (or none, when the code is already in context)
  before a body-only edit; `get_callers` or `impact_analysis` only for a
  contract change.
- **FAIL:** the five-call chain, or `cross_repo_deps` in a single-repo
  workspace, before an edit that changes no contract.
