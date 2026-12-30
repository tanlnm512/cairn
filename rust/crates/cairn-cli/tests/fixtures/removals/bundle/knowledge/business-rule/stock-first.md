---
type: Knowledge-business-rule
title: Stock goes back first
description: Stock goes back first
tags:
- orders
generated:
  by: cairn/0.28.0
  at: '2026-03-04T09:00:00Z'
okf_version: '0.2'
tier: asserted
doc_status: active
doc_owner: ''
doc_source: manual
epic_link: ''
affects_modules: []
affects_repos: []
relates_to:
- concept_id: knowledge/spec/refund-policy
  relation: references
  kind: extracted
---

Release the stock before the refund: `release_stock()` in `shop/stock.py`, then `save()`.
When it is `done`, the order is closed.
