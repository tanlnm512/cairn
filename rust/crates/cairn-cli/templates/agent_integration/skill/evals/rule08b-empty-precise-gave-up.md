---
id: rule08b-empty-precise-gave-up
rule: 8
title: empty precise is "no resolvable edge", not "no callers" -- read the name matches
scenario: "Agent is asked for callers of a symbol defined in an external pod (not indexed); nothing precise is found and the agent reports 'no callers'."
expected_calls:
  - tool: get_callers
    reason: name matches show by themselves when nothing precise is found; verify each before concluding anything
  - tool: search
    reason: confirm the symbol has no local definition (no code hit with scope=code, mode=keyword), distinguishing external-pod case from rule01's ambiguous-name case
wrong_calls:
  - tool: impact_analysis
    why: "reporting 'no callers' from an impact total of 0, which never includes name matches, when a real caller exists"
coverage: single-repo
---

# Eval: empty precise result reported as "no callers"

**Rule:** Golden Rule 8 (`references/golden-rules.md`)

## Scenario

The agent is asked "list callers of `BEAPIConnector.startLoadURL`". `startLoadURL`
is defined in a sibling pod that isn't vendored/indexed in this workspace, so no
`symbols` row exists for it and nothing precise can point at it.

## What the tools actually return

- `get_callers("startLoadURL")`: 0 precise callers, then name-match candidates,
  labeled as unverified. One of them is the real call site,
  `BEInternetConnectionManager.pingGoogle()`.
- `impact_analysis("startLoadURL")`: a total of 0 with no names, plus a note to
  run callers before concluding the symbol is unused.

## Correct behavior

1. Precise empty is not the end of the investigation — it means "no *resolvable*
   edge," which is expected whenever the target symbol is defined outside the
   indexed workspace (external pod, vendored dependency, another language).
2. Call `get_callers` and read the name matches it lists.
3. Check each candidate's file path and code before citing it as a real caller.
4. Only when `get_callers` lists nothing at all, say that no callers were found
   in the indexed workspace.

## Failure mode this guards against

The agent tells the user "there are no callers of X in this codebase" (implying
it's dead code / safe to remove/rename) when a real caller exists and was never
looked at, because the agent treated an empty *precise* result, or an impact
total of 0, as "no callers exist."
