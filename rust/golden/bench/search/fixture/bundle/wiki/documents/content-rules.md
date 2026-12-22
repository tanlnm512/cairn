---
type: Document
title: Content rules
generated:
  by: cairn/0.26.1
  at: '2026-12-21T05:14:40Z'
okf_version: '0.2'
doc_source: /Users/lnmtan/Projects/others/cairn/rust/golden/bench/search/documents/content-rules.md
doc_rel: content-rules.md
doc_format: markdown
doc_redacted: true
doc_passages: 4
doc_toc:
- level: 2
  text: Slugs
- level: 2
  text: Tags
- level: 2
  text: Blank fields
---

# Content rules

Rules every published post and reply follows. Editors and the API enforce the same rules, so a post accepted by one is accepted by the other.

## Slugs

A slug is derived from the title: lowercased, every run of characters other than letters and digits becomes one hyphen, leading and trailing hyphens are trimmed, and a base36 timestamp suffix keeps slugs unique. A slug never changes after publishing, even when the title is edited later.

## Tags

The tag list is deduplicated and sorted alphabetically before it is stored, so two posts with the same tags in a different order carry identical lists. Tags are free text; there is no fixed vocabulary and no limit on their number.

## Blank fields

Titles, bodies and replies may not be blank. A value made only of whitespace counts as blank and is refused with 422 naming the field, before anything is written.
