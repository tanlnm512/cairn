---
type: Document
title: Conduit API guide
generated:
  by: cairn/0.26.1
  at: '2026-12-21T05:14:40Z'
okf_version: '0.2'
doc_source: /Users/lnmtan/Projects/others/cairn/rust/golden/bench/search/documents/api-guide.md
doc_rel: api-guide.md
doc_format: markdown
doc_redacted: true
doc_passages: 5
doc_toc:
- level: 2
  text: Endpoints
- level: 2
  text: Pagination
- level: 2
  text: Request throttling
- level: 2
  text: Error format
---

# Conduit API guide

The Conduit API serves a small blogging platform: accounts, posts, discussion threads, favorites and follows. Every route lives under `/api` and speaks JSON in both directions.

## Endpoints

Accounts register with `POST /api/users`, sign in with `POST /api/users/login` and read themselves with `GET /api/user`. Posts are published with `POST /api/articles`, deleted with `DELETE /api/articles/:slug` and favorited with `POST /api/articles/:slug/favorite`. Replies go to `POST /api/articles/:slug/comments`, and `POST /api/profiles/:username/follow` follows an author.

## Pagination

List endpoints take `limit` and `offset` query parameters. The feed defaults to a limit of 20 and an offset of 0, caps the limit at 100, and orders results newest first, so a client pages by raising the offset by the limit it asked for.

## Request throttling

Each client gets a quota of 60 write requests per rolling minute, counted per account when signed in and per address otherwise. Throttling answers 429 with a Retry-After header giving the seconds to wait; reads are not throttled.

## Error format

Every failure body has the shape `{"errors": {"body": ["..."]}}`. The status tells the kind: 401 for a missing or invalid credential, 403 for a refused action, 404 for an unknown resource and 422 for input that fails validation.
