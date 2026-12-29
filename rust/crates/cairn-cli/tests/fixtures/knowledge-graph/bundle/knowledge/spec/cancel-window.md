---
type: Knowledge-spec
title: Cancel window
description: Cancel window
tags:
- orders
generated:
  by: cairn/0.28.0
  at: '2026-03-03T09:00:00Z'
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
  relation: relates-to
  kind: inferred
- concept_id: knowledge/spec/cancel-window-v1
  relation: supersedes
  kind: extracted
---

An order can be cancelled until it is packed. `OrderBook.cancel_order` does it.
