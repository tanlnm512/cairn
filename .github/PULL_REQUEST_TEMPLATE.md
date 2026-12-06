<!--
Review procedure: docs/review-checklist.md (blast radius via cairn tools +
post-task hygiene verification). Fill the checklist below; the reviewer
confirms each box. Layers 0-1 (pre-commit + CI) are automated -- this template
is the human/agent audit layer.
-->

## Summary

<!-- 1-3 lines: what & why. Link the issue if any. -->

Flows affected: <!-- F1–F9 ids from docs/flows/index.md, e.g. `F2, F7`; `none` for docs-only changes -->

## Change type

- [ ] Feature / improvement
- [ ] Bugfix
- [ ] Refactor (no behavior change)
- [ ] Docs / chore / CI

## Audit checklist

Author — confirm before requesting review (procedure: `docs/review-checklist.md`):

- [ ] **Blast radius checked** — `explore` + `impact_analysis` on changed public symbols; `cross_repo_deps("cairn")` if public API touched
- [ ] **Layering respected** — `ask_compass` on changed files; no documented-boundary violations
- [ ] **Module map current** — files created/moved/deleted are registered in `docs/modules/modules.json`; `cargo xtask module-map --check` green (new debt baselined via `--update-baseline`, never growth)
- [ ] **Graph updated** — `cairn update` ran so blast-radius is current
- [ ] **Memory recorded** — `record_memory` for any decision / pattern / mistake
- [ ] **Fallback/perf paths** — if the change alters a fallback or performance path, `cairn doctor` was run and the telemetry signal exposing the degradation is named
- [ ] **Tests** — change is covered (`cargo test --workspace`); new tests are hermetic (no PATH/HOME/env dependence; `result.stdout`, not `result.output`)
- [ ] **Flows** — `flows:` ids named above; `cargo xtask flow-coverage` regenerated `docs/flows/coverage.md` if test files changed (CI gates staleness)
- [ ] **CHANGELOG** — `[Unreleased]` entry added (feature/bugfix only)
- [ ] **Comment, doc & log brevity** — 1-line docstrings default, no commentary blocks, no decision logs in code, non-verbose logging (AGENTS.md §"Comment, doc, and log style")
- [ ] **Gates green** — pre-commit, cargo-deny, conventional PR title

## Blast-radius note

<!-- For anything signature-breaking or widely-used: name the callers/consumers
confirmed safe, or "none — new symbol". -->

## Verification

<!-- How you verified: commands run, manual checks, test results. -->
