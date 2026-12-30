---
type: Wiki-Article
title: 'Wiki: overview'
description: Wiki article for repo/overview
resource: overview
tags:
- repo
- wiki
generated:
  by: cairn/0.29.0
  at: '2026-03-09T09:00:00Z'
okf_version: '0.2'
page_id: overview
repo: repo
input_hash: 174fef08c05c0799c0c0d8a5bbc3c2f636e166751c79393c0084971baa56a85d
task_id: eea5615b2a1e
sources:
- path: shop/orders.py
- path: shop/payments.py
---

# repo architecture overview

Orders are cancelled by `cancel_order` in `shop/orders.py`. The card is paid back by `refund_card` and stock by `release_stock`.

## Sources

- [shop/orders.py](shop/orders.py)
- [shop/payments.py](shop/payments.py)
