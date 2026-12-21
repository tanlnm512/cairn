---
type: Knowledge-spec
title: Article feed pagination
description: How the article feed pages through results with limit and offset
resource: spec/feed-pagination
tags:
- spec
- feed
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
tier: asserted
doc_status: active
doc_owner: product
doc_source: manual
epic_link: ''
affects_modules: []
affects_repos: []
---

# Article feed pagination

The feed returns at most limit entries starting after offset entries, newest first.

- The limit defaults to 20 and is capped at 100; a larger value is clamped, never refused.
- The offset defaults to 0; an offset past the end returns an empty page, not an error.
- The response carries the total count so a client can render page numbers.
- Entries published while a reader pages may shift later pages by one; this is accepted.
