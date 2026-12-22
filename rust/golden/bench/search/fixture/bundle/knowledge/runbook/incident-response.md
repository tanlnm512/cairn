---
type: Knowledge-runbook
title: Incident response and escalation
description: What the on-call engineer does during an outage and when to escalate
resource: runbook/incident-response
tags:
- runbook
- incident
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

# Incident response and escalation

An incident starts when the 5xx rate stays above 2% for five minutes or a health check fails twice.

1. Acknowledge the page within 10 minutes and open an incident channel.
2. Post a status update every 30 minutes until the outage ends.
3. Escalate to the platform lead when the outage passes one hour or data loss is suspected.
4. Write the post-incident review within three working days.
