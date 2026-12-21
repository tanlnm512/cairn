---
type: Compass-Guide
title: src/repositories compass
description: Navigation guide for the conduit-mini data layer
resource: src/repositories
tags:
- conduit
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
---

# What Does This Module Do?
The data layer: each file wraps one in-memory table and exposes find, insert and delete helpers.

# Subsystems
Accounts, posts, replies, favorites and follow edges, one table each.

# Common Modification Patterns
Keep helpers free of business rules; take ids from `nextId` in `src/lib/db.ts`.

# Build-Failure Patterns
None recorded.

# Cross-Module Dependencies
Uses `src/lib/db.ts` only; called by the business layer in `src/services`.
