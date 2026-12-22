---
type: Tribal-pattern
title: 'Validation failures use unprocessable so clients get errors as 422'
description: 'Validation failures use unprocessable so clients get errors as 422'
tags:
- pattern
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
memory_status: tribal
memory_score: 0.8
memory_signals:
  graph_verification: 1.0
  cross_session_refs: 0
  agent_confidence: 0.85
  critic_score: 0.5
  freshness: 1.0
  reinforcement: 0.0
  authority: 0.5
memory_tier: tribal
tier: asserted
memory_type: pattern
memory_is_latest: true
memory_supersedes:
- memory/tribal/validation-failures-answer-403
memory_superseded_by: null
memory_stance: tentative
valid_from: '2026-11-02T10:00:00Z'
---

Blank or duplicate input is answered with `unprocessable`, which yields a 422 naming the field and the problem.
Why: the client form highlights the named field.
How to apply: reserve 400 for malformed JSON; field-level problems are 422.
