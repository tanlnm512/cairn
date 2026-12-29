---
type: Tribal-path
title: 'Path: how is the card paid back'
description: 'Path: how is the card paid back'
tags:
- path
- explore
generated:
  by: cairn/0.28.0
  at: '2026-04-10T09:00:00Z'
okf_version: '0.2'
memory_status: tribal
memory_score: 0.9
memory_signals:
  agent_confidence: 0.9
  freshness: 1
memory_tier: tribal
tier: asserted
memory_type: path
session_origin: path-cache
memory_is_latest: true
memory_supersedes: []
memory_superseded_by: null
path_tool: explore
path_intent: how is the card paid back
path_entry: refund_card
path_terms:
  card: 1.0
  paid: 1.0
path_steps:
- symbol: refund_card
  qualified: refund_card
  file: shop/payments.py
  line: 4
  role: entry
  depth: 0
  id: '0000000000000000000000000000001f'
  hash: be992afaeb7e4c9322cab2f3a3254c48f3395063eb6300789864c13bfb1fe099
- symbol: cancel_order
  qualified: OrderBook.cancel_order
  file: shop/orders.py
  line: 9
  role: call
  depth: 1
  parent: 1
  id: '00000000000000000000000000000012'
  hash: b92c0653353635eaeaa01fccbb9e1fe2177b217b3ea3f73796cc0646877f2e63
path_confirmations: 1
path_reuses: 0
valid_from: '2026-04-10T09:00:00Z'
---

Accepted explore path for: how is the card paid back
Entry: refund_card

1. `refund_card` in `shop/payments.py`
2. `cancel_order` in `shop/orders.py`
