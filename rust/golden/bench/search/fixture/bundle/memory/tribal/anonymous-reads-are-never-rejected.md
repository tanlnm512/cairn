---
type: Tribal-pattern
title: 'Public reads go through optionalAuth so anonymous visitors are never rejected'
description: 'Public reads go through optionalAuth so anonymous visitors are never rejected'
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
memory_supersedes: []
memory_superseded_by: null
memory_stance: tentative
valid_from: '2026-11-02T10:00:00Z'
---

Read endpoints that also work signed out are mounted with `optionalAuth`: it attaches the caller id only when a header is present and never rejects.
Why: anonymous visitors must still see public posts.
How to apply: pick it for reads whose shape changes for a signed-in caller; writes keep the strict guard.
