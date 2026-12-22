---
type: Tribal-pattern
title: 'Row ids in the in-memory db come from nextId'
description: 'Row ids in the in-memory db come from nextId'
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
valid_from: '2026-11-02T10:00:00Z'
---

`nextId` hands out one global sequence shared by every table, so ids are unique across tables, not per table.
Why: several handlers look rows up by id without knowing the table.
How to apply: never mint ids locally; call it for every new row.
