---
type: Compass
title: Retry the refund
description: Retry the refund
resource: shop/payments.py
tags:
- workaround
generated:
  by: cairn/0.28.0
  at: '2026-04-11T09:00:00Z'
okf_version: '0.2'
memory_status: canonical
memory_score: 0.615
memory_signals:
  agent_confidence: 0.7
  freshness: 1
tier: asserted
memory_type: workaround
session_origin: ''
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
valid_from: '2026-04-11T09:00:00Z'
---

The card service drops the first call to `refund_card`.
