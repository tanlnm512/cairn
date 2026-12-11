# Guardrail audit — cairn

**Date**: 2026-12-11
**Commit**: 480424f664d96d927eeb1c5d50effc3ff6cb5f22
**Scope**: whole repo · repo guardrails (shipped `agent_integration` skill templates excluded — product content, code-enforced)

## Baseline

- Stack: Rust workspace (`cargo`, `cargo xtask` gates), prek pre-commit (gitleaks, yaml/toml, comment-style, conventional-commit-subject, fmt, clippy), GitHub Actions (9 workflows incl. windows leg, parity oracles, cargo-deny, dependency-review, container smoke, weekly smoke, advisory review), SQLite.
- Checks measured: `cargo fmt --all -- --check` — 14.9s, exit 0, 0 lines · `cargo clippy --workspace --all-targets -- -D warnings` — 1277.9s, exit 0, 19 lines · `cargo test --workspace --no-fail-fast` — 1623.3s, exit 0, 1596 lines · `cargo build --release -p cairn-cli` — 747.0s, exit 0 · `cargo xtask comment-style` — 445.6s, exit 0, 1 line · `cargo xtask module-map --check` — 469.4s, exit 0, 55 lines · `cargo xtask check-doc-links` — 311.1s, exit 0, 1 line · `cargo xtask flow-coverage --check` — 310.5s, exit 0, 3 lines · `cargo xtask conformance-table --check` — 747.5s, exit 0, 1 line · `cargo xtask scip-fixture --check` — 310.9s, exit 0, 1 line · `cargo xtask skill-evals` — 308.6s, exit 0, 22 lines · `prek run --all-files` — 741.9s, exit 0 (parallel 1623.3s, serial 7308.6s). Caveat: the batch ran all 12 in parallel per the audit protocol; every cargo command serializes on one build lock, so each wall time includes queue wait. The signal: all gates exit 0 and the seven ratchets are near-silent (1–3 lines) — instant once `xtask` is built; the measured seconds are lock wait, not gate cost.
- Not run: `cargo deny --config rust/deny.toml check advisories licenses` — fetches the advisory DB (network) · `cargo xtask parity --store …` / `cargo xtask cli-golden` / `bash scripts/g2_check.sh` — hermetic but multi-minute release-build + frozen-oracle replay legs; rust-parity.yml enforces them on every PR · `make ci-local` — pulls Linux container images (network) · `make verify-protection` — needs gh admin auth + network (deliberately maintainer-only, Makefile:50–55) · `cargo xtask baseline` / `closure-bench` / `flow-bench` / `agent-eval` — measurement harnesses, not gates (agent-eval spends model tokens and refuses under CI) · standalone `gitleaks` — not on PATH; covered by `prek run` above.
- Recurring failures: cross-platform fix class (c221d352, a2e27a02, accee38f, d739cfde, 40ff2316 — PATH casing, `.exe`, pid signalling, native separators) — now guarded by the windows CI leg (rust.yml:68–92) · help/skill-text drift (2f7355db "correct three help strings", 833ae8fb "shipped agent skill disagreed with the code") — the sections guard (rust/crates/cairn-cli/src/help.rs, tests in config_display.rs) pins section *coverage*, not section *content*; see G-02.
- Already strong: gitleaks before any push; conventional-commit subject mirrored in hook + CI (ci.yml:24); windows clippy/test/build leg; frozen-oracle parity (`self`/`yarl`/`attrs` + cli-golden + g2) on every PR; seven quality ratchets in CI (ci.yml:89–120); doc-links gate; cargo-deny + PR dependency-review; Dockerfile smoke; weekly smoke; advisory pre-submit review (review.yml). CI-side `missing_from_ci` came back empty.

## Context inventory

| Path | Bytes | Load | Classification | Cut |
|---|---|---|---|---|
| AGENTS.md | 288 | always | restates build/test/gates accurately; omits the quality ratchets and the oracle replays an agent needs before PRs (G-01) | 0 |
| rust/crates/cairn-cli/templates/agent_integration/skill/SKILL.md#description | 477 | always | shipped prompt — out of scope this audit | 0 |
| rust/crates/cairn-cli/templates/agent_integration/skill/SKILL.md | 7169 | on-invoke | shipped prompt — out of scope; its designated drift guard is the manual `cargo xtask agent-eval` | 0 |
| …/skill/references/{golden-rules,tools,tool-behaviors,decision-tree,task-queue,cli-fallback}.md | 34305 | on-reference | shipped prompt — out of scope | 0 |
| CONTRIBUTING.md | — | linked (on request) | human doc; commands verified accurate; two prose-only rules become G-03/G-04 | 0 |

No stale numbers in the always-loaded prose; `context.files` totals 42 kB, of which 41.9 kB is shipped product skill. The on-repo always surface is one 288-byte file — already minimal, keep it that way.

## Not warranted

- Axis 1 (type-level restructuring): `history.hotspots` empty over 300 commits; the recurring duplication class (cross-platform handling) is already CI-guarded by the windows leg — no twin-file evidence remains.
- Axis 3 formal methods (TLA+/Z3/contracts): the only concurrency surface (store WAL swap, registry locks) already carries dedicated tests and a fix history (792dbc93, 8ffd4b23); property/mutation techniques would not pay past 1,116 tests + frozen-oracle replays.
- Axis 4 rollout guards / runtime hardening: local CLI + loopback daemon, no service rollout; boundary hardening already shipped in audit waves (f0864b32 host/auth gates, 4fd24ce4 non-loopback Host refusal).

## Recommendations

### G-01 — One local command for the CI-only quality ratchets, surfaced in AGENTS.md

- **Evidence**: ci.yml:89–120 runs seven ratchets (comment-style, check-doc-links, module-map --check, flow-coverage --check, conformance-table --check, scip-fixture --check, skill-evals) that no local command bundles: Makefile:1 lists no aggregate target and rust/crates/xtask/src/main.rs:61–90 dispatches only singletons; AGENTS.md:5–7 names only build/test/fmt/clippy, and the oracle replays an agent owes before a PR (CONTRIBUTING.md:40–47) appear nowhere always-loaded. Measured: each ratchet is near-silent and instant warm, yet a doc/flow/skill edit at HEAD learns of breakage only after CI runs.
- **Failure prevented**: an agent edits docs/, flows.json, or a skill eval, runs the AGENTS.md gates (green), pushes, and the quality-ratchet job fails — a CI round-trip per mistake.
- **Fix**: add a `make gates` target (and/or `cargo xtask gates`) that runs the seven ratchets serially with stop-on-first-failure and echoes the failing command; then add one AGENTS.md line: "Quality ratchets (docs/flows/skills/module map): `make gates`; frozen-oracle replays: `cargo xtask parity --store self && cargo xtask cli-golden`". Failure message = the sub-gate's own output, which already names the file.
- **Effort**: < 1h
- **Verification**: `make gates` exits 0 on a clean tree; then intentionally break a doc link and see it exit non-zero naming the file.
- **Status**: done — make gates exit 0 clean; with a planted broken link it exited 2 printing "docs/architecture.md: broken link [does-not-exist-page.md]"; exit 0 again after restore

### G-02 — Freeze subcommand `--help` output in cli-golden so help prose drift fails CI

- **Evidence**: fix 2f7355db ("correct three help strings") shows help prose rots silently; rust/crates/xtask/src/cli_golden.rs freezes live-vs-frozen CLI cases and fails with "live != frozen; re-record the fixtures" (cli_golden.rs:1406), but its case list contains no `--help` invocation; the sections guard in rust/crates/cairn-cli/src/help.rs + config_display.rs pins only that every command sits in a section, not what the section says.
- **Failure prevented**: an agent renames a flag or rewords an `about` string and ships help text that contradicts the parser — the exact class 2f7355db fixed by hand.
- **Fix**: add one golden case per subcommand capturing `cairn <subcommand> --help` (they are pure stdout, already scrubbed by the existing ScrubRule machinery); intentional help edits re-record with `--record`.
- **Effort**: half-day
- **Verification**: `cargo xtask cli-golden` fails naming the subcommand after an unstaged help-string edit; passes after `--record`.
- **Status**: done — recorded 185 cases (34 help); replay 185/185 golden-equal; a one-word help edit failed with "FAIL --help: stdout line 59: … PROOF-EDIT" exit 1; after restore, 185/185 again

### G-03 — Gate the "no new runtime dependency without a recorded decision" rule with a baseline

- **Evidence**: CONTRIBUTING.md:132–134 states the rule in prose only; the nearest mechanical check, cargo-deny (rust.yml:95–106), audits advisories and licenses and has no dep baseline (rust/deny.toml config), so a new `[dependencies]` entry passes every gate.
- **Failure prevented**: an agent adds a convenience crate to Cargo.toml to solve a task, violating the deliberate lightweight-install constraint (no local inference, no network) that no reviewer rule catches mechanically.
- **Fix**: add a deps-baseline ratchet in the repo's existing pattern (scripts/deps-baseline.json listing runtime deps, an xtask check wired into the quality-ratchet leg) whose failure reads: "new runtime dependency `<crate>` in Cargo.toml — record a decision (docs/) and update scripts/deps-baseline.json, or remove it"; refuses growth like comment-style.
- **Effort**: half-day
- **Verification**: `cargo xtask deps-baseline --check` exits 0 at HEAD; adding a dummy dep to Cargo.toml makes it fail naming the crate.
- **Status**: done — baseline seeded (8 crates, 69 deps), check exit 0; a planted `regex` dep in cairn-store failed with "new runtime dependency cairn-store/regex -- record a decision … or remove it" exit 1; restore → exit 0; 2 unit tests pass; CONTRIBUTING.md now points at the gate

### G-04 — Enforce the DCO sign-off the contribution docs promise

- **Evidence**: CONTRIBUTING.md:144–170 asks every contributor to certify via `Signed-off-by`, but a grep across .github/ and scripts/hooks/ finds zero DCO enforcement (no workflow, no commit-msg hook — scripts/hooks/commit-subject.sh checks the subject only), so an unsigned outside PR passes every required check.
- **Failure prevented**: an outside contribution merges without the certification the licensing section attests to, contradicting the repo's own DCO promise.
- **Fix**: one small CI job on `pull_request` that runs `git log --format='%B' origin/main..HEAD` and fails per unsigned commit naming the SHA and the fix (`git commit -s` / `git config format.signoff true`); maintainer PRs (owner/member/collaborator) are exempt, since none of the last 40 commits — all the maintainer's — carry a sign-off.
- **Effort**: < 1h
- **Verification**: open (or simulate) a PR whose commits lack `Signed-off-by:` and see the job fail naming the SHA; a signed push turns it green.
- **Status**: done — simulated locally without pushing: the job's loop over unsigned main commits printed "::error::480424f6… is missing Signed-off-by" and exited 1; over a synthetic signed commit it exited 0; dco.yml validated as YAML

## Roadmap

- **Quick wins**: G-01, G-04
- **Foundations**: G-02, G-03
- **Defer**: none
