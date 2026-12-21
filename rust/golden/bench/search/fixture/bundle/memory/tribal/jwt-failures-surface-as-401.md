---
type: Tribal-decision
title: 'Expired or forged JWTs surface as 401 from verifyToken'
description: 'Expired or forged JWTs surface as 401 from verifyToken'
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

`verifyToken` is the one place a JWT is checked; it turns any jwt.verify failure into a 401 instead of letting the library exception escape.
Why: clients retry a 401 by logging in again, while a 500 pages the on-call.
How to apply: never call jwt.verify directly; send every bearer check through this function.
