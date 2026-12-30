---
type: Tribal-decision
title: Stock goes back before the refund
description: Stock goes back before the refund
resource: shop/stock.py
tags:
- decision
generated:
  by: cairn/0.28.0
  at: '2026-04-01T09:00:00Z'
okf_version: '0.2'
memory_status: tribal
memory_score: 0.8
memory_signals:
  agent_confidence: 0.7
  freshness: 1
memory_tier: tribal
tier: asserted
memory_type: decision
session_origin: ''
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
valid_from: '2026-04-01T09:00:00Z'
stance: preferred
---

`release_stock` runs before the refund of a cancelled order.

How to apply: release the stock first, then call the payment service.
