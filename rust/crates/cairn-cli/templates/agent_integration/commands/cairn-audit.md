---
description: Audit every cairn layer (OKF validation, stale references, memory stats, decay). Use for a periodic health check.
---

# Full System Audit

Run a comprehensive health check across all layers. Validation and maintenance
steps are bulk operations — CLI is the correct surface for these (Golden Rule 10).

1. `cairn status` -- overall system status (cross-layer health; no MCP aggregate)
2. `cairn validate` -- OKF conformance
3. `cairn validate-paths` -- check for stale file and symbol references
4. `cairn memory stats` -- memory distribution by tier
5. `cairn memory decay` -- clean up stale memories

For targeted MCP-side checks during the audit:
- `search("<area>", scope="memory", tier="tribal")` to spot-check tribal-memory quality
- `search("<module>", scope="docs")` to check which documents cover a module
- `impact_analysis` (plus `cross_repo_deps` when several repos are indexed,
  Golden Rule 9) to validate any blast-radius claims in existing docs

Report:
- Conformance/stale-reference issues
- Memory tier distribution and health
- Recommendations for improving coverage
