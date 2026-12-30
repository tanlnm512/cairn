---
type: Tribal-path
title: 'Path: an order is cancelled'
description: 'Path: an order is cancelled'
tags:
- path
- story
generated:
  by: cairn/0.28.0
  at: '2026-04-09T09:00:00Z'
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
path_tool: story
path_intent: an order is cancelled
path_entry: cancel_order
path_terms:
  order: 1.0
  cancel: 1.0
path_steps:
- symbol: cancel_order
  qualified: OrderBook.cancel_order
  file: shop/orders.py
  line: 9
  role: entry
  depth: 0
  id: '00000000000000000000000000000012'
  hash: b92c0653353635eaeaa01fccbb9e1fe2177b217b3ea3f73796cc0646877f2e63
- symbol: release_stock
  qualified: release_stock
  file: shop/stock.py
  line: 1
  role: call
  depth: 1
  parent: 1
  id: '00000000000000000000000000000028'
  hash: d46f5e4772355e35c7181f7bc623ab4af6132a1a52f9b9753b0a9735c462b10e
- symbol: refund_card
  qualified: refund_card
  file: shop/payments.py
  line: 4
  role: call
  depth: 1
  parent: 1
  id: '0000000000000000000000000000001f'
  hash: be992afaeb7e4c9322cab2f3a3254c48f3395063eb6300789864c13bfb1fe099
path_confirmations: 1
path_reuses: 0
valid_from: '2026-04-09T09:00:00Z'
---

Accepted story path for: an order is cancelled
Entry: cancel_order

1. `cancel_order` in `shop/orders.py`
2. `release_stock` in `shop/stock.py`
3. `refund_card` in `shop/payments.py`
