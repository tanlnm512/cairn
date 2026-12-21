---
type: Tribal-decision
title: 'Follow edges are written only through insertFollow'
description: 'Follow edges are written only through insertFollow'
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

`insertFollow` appends one follower-followee edge; the caller looks for an existing edge first, so the edges never hold duplicates.
Why: follower counts are derived by scanning the edges, and a duplicate edge inflates them.
How to apply: run the is-following check before every call.
