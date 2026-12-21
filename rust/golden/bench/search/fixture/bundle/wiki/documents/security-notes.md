---
type: Document
title: Security notes
generated:
  by: cairn/0.26.1
  at: '2026-12-21T05:14:40Z'
okf_version: '0.2'
doc_source: /Users/lnmtan/Projects/others/cairn/rust/golden/bench/search/documents/security-notes.md
doc_rel: security-notes.md
doc_format: markdown
doc_redacted: true
doc_passages: 4
doc_toc:
- level: 2
  text: Session tokens
- level: 2
  text: Password storage
- level: 2
  text: Signing secret
---

# Security notes

How Conduit protects accounts and sessions. Read this before changing sign-in, session or secret handling, and keep it in step with the code.

## Session tokens

Sessions are stateless. After sign-up or sign-in the API returns a signed JWT whose subject is the account id. A session token expires seven days after it is issued; there is no refresh endpoint, so clients sign in again when it lapses. Protected endpoints expect the header `Authorization: Token <jwt>`, and a missing or invalid one is answered with 401.

## Password storage

Passwords are never stored in clear text. Each password gets a fresh random 16-byte salt and is kept as the salt and a salted sha256 digest joined by a colon. Verification recomputes the digest from the candidate and checks it with a timing safe compare, so the time taken does not reveal how many characters matched.

## Signing secret

The JWT signing secret is read from the JWT_SECRET environment variable at start-up. The development fallback value must never reach production. Rotating the secret signs every session out at once; follow the rotation runbook in the knowledge base and announce the window first.
