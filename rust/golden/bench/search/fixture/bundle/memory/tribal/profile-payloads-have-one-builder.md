---
type: Tribal-pattern
title: 'Profile payloads are built only by toProfileView'
description: 'Profile payloads are built only by toProfileView'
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
memory_stance: preferred
valid_from: '2026-11-02T10:00:00Z'
---

Every handler that returns a profile builds it with `toProfileView`, which exposes the public fields plus the viewer-relative flag.
Why: the stored record carries fields that must never leave the API.
How to apply: add new public fields there, never at the call sites.
