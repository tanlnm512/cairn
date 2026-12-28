---
type: Document
title: Operations handbook
generated:
  by: cairn/0.28.0
  at: '2026-12-25T15:47:20Z'
okf_version: '0.2'
doc_source: <DIR>/docs/operations.md
doc_rel: operations.md
doc_format: markdown
doc_redacted: true
doc_passages: 4
doc_toc:
- level: 2
  text: Nightly cleanup
- level: 2
  text: Caching
- level: 2
  text: Backups
- level: 2
  text: Incidents
---

# Operations handbook

## Nightly cleanup

A scheduled job removes drafts that nobody touched for ninety days.

## Caching

Article pages are cached for one hour. A deleted article must leave the cache at once.

## Backups

The article store is copied every night and kept for two weeks.

## Incidents

When readers see an old page, purge the page cache and publish the article again.
