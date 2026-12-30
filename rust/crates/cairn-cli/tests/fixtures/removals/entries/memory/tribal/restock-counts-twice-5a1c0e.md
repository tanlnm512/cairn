---
type: Tribal-mistake
title: Restock counts twice
description: Restock counts twice
resource: shop/stock.py
tags:
- mistake
generated:
  by: cairn/0.29.0
  at: '2026-04-13T09:00:00Z'
okf_version: '0.2'
memory_status: tribal
memory_score: 0.8
memory_signals:
  agent_confidence: 0.8
  freshness: 1
memory_tier: tribal
tier: asserted
memory_type: mistake
session_origin: ''
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
valid_from: '2026-04-13T09:00:00Z'
---

A second call to `restock` adds the line again. `restock_everything` in `shop/stock.py` does not exist.
