---
type: Tribal-decision
title: 'Current user lookups go through findUserById'
description: 'Current user lookups go through findUserById'
tags:
- decision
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
memory_type: decision
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
memory_stance: preferred
valid_from: '2026-11-02T10:00:00Z'
---

The current-user read resolves the id from the bearer claim with `findUserById`; email and username lookups serve sign-up and sign-in only.
Why: emails change, the id never does.
How to apply: anything keyed by the caller resolves by id.
