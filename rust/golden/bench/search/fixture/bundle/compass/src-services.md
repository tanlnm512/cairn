---
type: Compass-Guide
title: src/services compass
description: Navigation guide for the conduit-mini business layer
resource: src/services
tags:
- conduit
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
---

# What Does This Module Do?
The business layer: one file per feature area holds the rules for accounts, posts, replies and follows.

# Subsystems
Account sign-up and sign-in, credential hashing, bearer credentials, post publishing and removal, favorites, replies, follows.

# Common Modification Patterns
Add a rule in the feature's file and raise an HTTP failure from `src/lib/errors.ts`; never touch the tables directly.

# Build-Failure Patterns
None recorded.

# Cross-Module Dependencies
Calls the data layer in `src/repositories`; called by the request handlers in `src/controllers`.
