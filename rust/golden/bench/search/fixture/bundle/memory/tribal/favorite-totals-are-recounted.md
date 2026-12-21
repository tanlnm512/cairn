---
type: Tribal-decision
title: 'Favorite totals are recomputed by countFavorites on every read'
description: 'Favorite totals are recomputed by countFavorites on every read'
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

`countFavorites` scans the favorite rows each time a view is built; there is no cached counter column.
Why: a stored counter drifted when two clients favorited at once.
How to apply: if the scan gets slow, index the rows by post id instead of caching a total.
