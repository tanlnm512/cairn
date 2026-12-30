---
type: Task
title: 'wiki-page-revise: repo/shop'
resource: repo/shop
tags:
- wiki-page-revise
generated:
  by: cairn/0.29.0
  at: '2026-03-09T09:00:00Z'
status: in-progress
okf_version: '0.2'
task_kind: wiki-page-revise
assigned_to: fixture
attempt: 2
result_path: ''
completed_at: ''
claimed_at: '2026-03-09T09:00:00Z'
facts:
  title: shop
  description: 'Module shop: 5 indexed files.'
  module: shop
  seeds:
    docs: []
    files:
    - shop/config.py
    - shop/mailer.py
    - shop/orders.py
    - shop/payments.py
    - shop/stock.py
    symbols:
    - format_amount
    - refund_card
    - release_stock
    - restock
    - send_receipt
    - OrderBook
    - __init__
    - admin_settings
    - cancel_order
    - config
  input_hash: cf26a434b237ebeef2939f055c51a0fe84218061463c94e1d4322996ad13d897
  repo: repo
  errors:
  - 'Hallucinated/unresolved file path: shop/payments.py:4'
  parent_task_id: 19cc9fa99998
---

# Task: wiki-page-revise

**Resource:** `repo/shop`  
**Status:** in-progress  
**Attempt:** 2/4

## Facts (graph-grounded — do not invent beyond these)
**title:** shop
**description:** Module shop: 5 indexed files.
**module:** shop
**seeds:** {'docs': [], 'files': ['shop/config.py', 'shop/mailer.py', 'shop/orders.py', 'shop/payments.py', 'shop/stock.py'], 'symbols': ['format_amount', 'refund_card', 'release_stock', 'restock', 'send_receipt', 'OrderBook', '__init__', 'admin_settings', 'cancel_order', 'config']}
**input_hash:** cf26a434b237ebeef2939f055c51a0fe84218061463c94e1d4322996ad13d897
**repo:** repo
**errors:** ['Hallucinated/unresolved file path: shop/payments.py:4']
**parent_task_id:** 19cc9fa99998

## Output spec
The previous wiki draft had factual errors (listed in facts.errors). Rewrite the article fixing ONLY those errors; keep correct content. Only reference files/symbols from the facts seeds; never reference anything outside the graph. End with a `## Sources` footer.

Write your result, then run: `cairn task complete a32f9afe8ac5`
