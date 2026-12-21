---
type: Wiki-Article
title: 'Wiki: architecture'
description: Layered architecture of conduit-mini
resource: architecture
tags:
- conduit
- wiki
generated:
  by: cairn/search-bench
  at: '2026-11-02T10:00:00Z'
okf_version: '0.2'
---

# Architecture

conduit-mini is a layered architecture with four layers, each calling only the one below it.

- Routes bind an HTTP verb and path to a controller and choose the guard that runs first.
- Controllers read the request, call one service function and shape the response status.
- Services hold the business rules and raise HTTP failures.
- Repositories own the in-memory tables and know nothing about HTTP.

`createApp` mounts every route group under /api and installs the failure handler last.
