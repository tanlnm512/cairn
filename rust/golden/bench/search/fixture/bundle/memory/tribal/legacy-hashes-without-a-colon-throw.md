---
type: Tribal-mistake
title: 'verifyPassword throws when a stored hash has no colon'
description: 'verifyPassword throws when a stored hash has no colon'
tags:
- mistake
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
memory_type: mistake
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
memory_stance: preferred
valid_from: '2026-11-02T10:00:00Z'
---

`verifyPassword` splits the stored value on a colon; a legacy hash without one makes the check throw instead of returning false.
Why: imported legacy rows broke sign-in with a 500.
How to apply: migrate legacy hashes before enabling the import; never catch the throw here.
