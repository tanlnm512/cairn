---
type: Tribal-pattern
title: 'Validation failures use forbidden so clients get errors as 403'
description: 'Validation failures use forbidden so clients get errors as 403'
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
memory_is_latest: false
memory_supersedes: []
memory_superseded_by: memory/tribal/validation-failures-answer-422
memory_stance: preferred
valid_from: '2026-11-02T10:00:00Z'
---

Blank or duplicate input is answered with `forbidden`, which yields a 403 with the problem text.
Why: one status for every refused write kept the client simple.
How to apply: replaced; field-level problems are 422 now.
