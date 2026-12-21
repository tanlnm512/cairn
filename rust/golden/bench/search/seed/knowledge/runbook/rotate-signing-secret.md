---
type: Knowledge-runbook
title: Rotate the JWT signing secret
description: Steps to rotate the JWT signing secret without a partial outage
resource: runbook/rotate-signing-secret
tags:
- runbook
- security
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
tier: asserted
doc_status: active
doc_owner: platform
doc_source: manual
epic_link: ''
affects_modules: []
affects_repos: []
---

# Rotate the JWT signing secret

Rotation invalidates every issued session at once, so plan it for the quietest hour and announce it a day ahead.

1. Generate a new 64-byte random secret in the secret manager.
2. Set JWT_SECRET to the new value on every instance in a single deploy; mixed values reject half the sessions.
3. Restart the instances and confirm that a fresh sign-in succeeds.
4. Revoke the old secret in the secret manager and record the rotation date.
