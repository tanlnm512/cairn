---
type: Knowledge-workflow
title: Cancel an order
description: Cancel an order
resource: OrderBook.cancel_order
generated:
  by: cairn/0.28.0
  at: '2026-03-07T09:00:00Z'
okf_version: '0.2'
tier: asserted
doc_status: active
doc_owner: ''
doc_source: manual
epic_link: ''
affects_modules: []
affects_repos: []
steps:
- name: Release stock
  description: Put the lines back
  symbol: release_stock
  file: shop/stock.py
- name: Refund
  description: Pay the card back
  symbol: refund_card
  file: shop/payments.py
---

# Cancel an order

1. **Release stock**
   Put the lines back
   - symbol: `release_stock`
   - file: `shop/stock.py`
2. **Refund**
   Pay the card back
   - symbol: `refund_card`
   - file: `shop/payments.py`
