---
type: Document
title: Cancel rules
generated:
  by: cairn/0.28.0
  at: '2026-12-28T08:56:16Z'
okf_version: '0.2'
doc_source: <DIR>/docs/linked/cancel-rules.md
doc_rel: cancel-rules.md
doc_format: markdown
doc_redacted: true
doc_passages: 1
doc_toc: []
---

# Cancel rules

An order can be cancelled until it is packed. See [returns](returns.md#later) and
[the order code](../../repo/shop/orders.py). `cancel_order` does the work and
`refund_card()` pays the card back.

The policy is knowledge/spec/refund-policy. The [old rules](old-rules.md) are gone.
