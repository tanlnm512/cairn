---
type: Tribal-decision
title: 'Slug suffixes could drop the timestamp'
description: 'Slug suffixes could drop the timestamp'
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
memory_stance: contested
valid_from: '2026-11-02T10:00:00Z'
---

`slugify` appends a base36 timestamp to every slug; one proposal drops it and retries on a collision instead.
Why: readers dislike the opaque suffix in shared links.
How to apply: undecided; keep the suffix until the retry path exists.
