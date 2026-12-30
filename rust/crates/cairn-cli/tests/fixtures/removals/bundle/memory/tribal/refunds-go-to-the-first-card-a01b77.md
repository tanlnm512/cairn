---
type: Tribal-decision
title: Refunds go to the first card
description: Refunds go to the first card
tags:
- decision
generated:
  by: cairn/0.28.0
  at: '2026-04-02T09:00:00Z'
okf_version: '0.2'
memory_status: tribal
memory_score: 0.7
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
valid_from: '2026-04-02T09:00:00Z'
---

We never refund to another card; `refund_card()` takes the card of the order.

How to apply: keep the card on the order.
