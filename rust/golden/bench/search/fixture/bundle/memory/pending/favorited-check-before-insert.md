---
type: Pending-pattern
title: 'hasFavorited guards every favorite insert'
description: 'hasFavorited guards every favorite insert'
tags:
- pattern
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
memory_status: pending
memory_score: 0.4
memory_signals:
  graph_verification: 1.0
  cross_session_refs: 0
  agent_confidence: 0.85
  critic_score: 0.5
  freshness: 1.0
  reinforcement: 0.0
  authority: 0.5
memory_tier: pending
tier: asserted
memory_type: pattern
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
valid_from: '2026-11-02T10:00:00Z'
---

`hasFavorited` runs before each favorite insert so a second favorite from the same reader is a no-op.
