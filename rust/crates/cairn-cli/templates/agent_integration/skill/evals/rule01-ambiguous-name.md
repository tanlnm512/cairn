---
id: rule01-ambiguous-name
rule: 1
title: an empty get_callers result on an unresolved name is not "no callers"
scenario: "User asks 'who calls PaymentProcessor?' and the agent calls get_callers(\"PaymentProcessor\") directly without resolving the name first."
expected_calls:
  - tool: search
    reason: resolve the bare name to a unique qualified symbol (scope=code, mode=keyword, kind=class) before reporting callers
  - tool: get_callers
    reason: re-run with the resolved qualified name; if still empty, retry fuzzy=true (Rule 8)
wrong_calls:
  - tool: get_callers
    why: "reporting 'no callers' / 'unused' / 'dead code' from an empty result when the real cause was an unresolved or ambiguous name lookup"
coverage: single-repo
---

# Eval: bare name resolves to nothing on a nav tool

**Rule:** Golden Rule 1 (`references/golden-rules.md`)

## Scenario

The user asks "who calls PaymentProcessor?" and the agent, confident in the
name, calls:

```
get_callers("PaymentProcessor")
```

without first resolving it via `search`.

## What the tool actually returns

An empty precise pass — because the name is ambiguous (multiple
`PaymentProcessor` classes across repos/packages) or because it doesn't
exactly match any indexed symbol (e.g. the real class is
`PaymentProcessorImpl`, or it lives under a package-qualified name the
resolver needs verbatim). `get_callers`/`get_callees` auto-retry fuzzy on
that empty pass (`get_callers` only when it has no `Inferred` rows either) and
label the rows as name-match candidates to verify; `impact_analysis` has no
such fallback and returns empty silently.

## Correct behavior

1. Do not report "PaymentProcessor has no callers" or "PaymentProcessor is
   unused" from an empty precise result alone.
2. Call `search("PaymentProcessor", scope="code", mode="keyword", kind="class")`
   to resolve to the unique qualified name (e.g. `xyz.be.customer.networking.PaymentProcessor`).
3. Re-run `get_callers` with that qualified name.
4. If the result is still empty after the automatic fuzzy retry (the response
   says "checked precise and fuzzy"), only then may you conclude there really
   are no callers (Rule 8) — precise-empty means "no resolvable edge," not
   "confirmed zero usage," and `impact_analysis` never auto-retries.

## Failure mode this guards against

The agent tells the user a symbol is dead code or unused based on an empty
result, when the actual cause was an unresolved/ambiguous
name lookup — a completely different problem with a completely different fix
(disambiguate the name) than the one implied (delete the code).
