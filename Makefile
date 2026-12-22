.PHONY: evals gates ci-local ci-local-rust ci-local-parity ci-local-clean clean-stale comment-style comment-style-shrink module-map module-map-init module-map-shrink deps-baseline verify-protection release help

evals:
	cargo xtask skill-evals

# Local bundle for the CI quality-ratchet job (.github/workflows/ci.yml):
# every doc/flow/skill/module-map gate in one command; make stops on the
# first failure and that gate's own message names the file.
gates:
	@cargo xtask comment-style $(ARGS)
	@cargo xtask check-doc-links
	@cargo xtask module-map --check
	@cargo xtask flow-coverage --check
	@cargo xtask conformance-table --check
	@cargo xtask scip-fixture --check
	@cargo xtask skill-evals
	@cargo xtask deps-baseline --check

# Clean-room CI replication: run the CI jobs in a bare Linux container via
# Apple's `container` CLI (Virtualization framework -- no Docker needed).
# No host PATH/HOME/agent CLIs/state -- the same environment a GitHub runner
# has. Catches non-hermetic tests (green locally only because of the dev
# machine) BEFORE pushing. Mirrors .github/workflows/ci.yml job-by-job;
# Rust toolchain, cargo, and prek caches persist under .cache/ci-local/ (gitignored).
# Jobs: scripts/ci-local.sh [precommit|rust|parity]
# CI_LOCAL_ARCH=linux/amd64 runs the x86-64 image via Rosetta for runner parity.
ci-local:
	scripts/ci-local.sh precommit
	@echo ""
	@echo "clean-room pre-commit gates green"

ci-local-rust:
	scripts/ci-local.sh rust
	@echo ""
	@echo "clean-room rust gates green (fmt/clippy/test/deny)"

ci-local-parity:
	scripts/ci-local.sh parity
	@echo ""
	@echo "clean-room parity gates green (self replay + golden + G2 base)"

ci-local-clean:
	scripts/ci-local.sh clean

# cargo-sweep never touches incremental/, so stale sessions are pruned separately.
STALE_DAYS ?= 3
clean-stale:
	@command -v cargo-sweep >/dev/null || { echo "missing cargo-sweep: cargo install --locked cargo-sweep"; exit 1; }
	@mkdir -p rust/target
	cargo sweep --time $(STALE_DAYS)
	find rust/target -type d -path '*/incremental/*' -prune -mtime +$(STALE_DAYS) -exec rm -rf {} +
	@du -sh rust/target

# Quality ratchets; module flags travel through ARGS because make consumes a
# literal --json itself, so the JSON spelling is ARGS=--json.
comment-style:
	@cargo xtask comment-style $(ARGS)

# Rewrites the comment baseline after cleanup; refuses growth.
comment-style-shrink:
	@cargo xtask comment-style --update $(ARGS)

# Module registry vs code drift gate; regenerates docs/modules/module-map.md.
module-map:
	@cargo xtask module-map $(ARGS)

# Seeds the module debt baseline (first run only); refuses to overwrite.
module-map-init:
	@cargo xtask module-map --init $(ARGS)

# Rewrites the module baseline after cleanup; refuses growth.
module-map-shrink:
	@cargo xtask module-map --update-baseline $(ARGS)

# Runtime-dependency drift gate; regenerates scripts/deps-baseline.json with
# --update after a recorded decision.
deps-baseline:
	@cargo xtask deps-baseline --check $(ARGS)

# Maintainer-only main protection check; gh needs admin-scoped auth.
# Deliberately not wired into CI.
PROTECTION_REPO ?= tanlnm512/cairn
verify-protection:
	@cargo xtask verify-protection \
	  --repo $(PROTECTION_REPO) $(ARGS)

# Release walkthrough -- prints the steps AND previews the next bump.
# Does NOT modify anything; the dry-run just shows what bump would do.
# Full details: docs/release-checklist.md "Cutting a release".
release:
	@echo "┌─ Release checklist ───────────────────────────────────────────"
	@echo "│"
	@echo "│  0. You are on main, pulled, working tree clean, CI green."
	@echo "│     Run the pre-release checks (tests, build, etc.) in"
	@echo "│     docs/release-checklist.md first."
	@echo "│"
	@echo "│  1. Finalize CHANGELOG.md: move [Unreleased] -> [X.Y.Z] - YYYY-MM-DD"
	@echo "│     (use the draft printed below as a starting point)."
	@echo "│"
	@echo "│  2. cargo xtask bump"
	@echo "│     Moves Cargo.toml, Cargo.lock, and pyproject.toml, commits,"
	@echo "│     tags vX.Y.Z. CHANGELOG stays hand-maintained."
	@echo "│"
	@echo "│  3. Land the release commits on main, then push the tag."
	@echo "│     main is branch-protected (PRs required), so either:"
	@echo "│       - PR: branch off, gh pr create, merge, then tag-push, OR"
	@echo "│       - tag-first: push the tag now, sync main via PR after."
	@echo "│     git push origin vX.Y.Z"
	@echo "│     The tag push triggers release.yml (PyPI + GitHub Release)"
	@echo "│     and release-rust.yml (binary tarballs)."
	@echo "│"
	@echo "│  Watch: gh run watch \$$(gh run list --workflow=release.yml -L1 -q '.[0].databaseId')"
	@echo "└──────────────────────────────────────────────────────────────"
	@echo ""
	@echo "Preview of the next bump (dry-run, nothing is written):"
	@echo ""
	@cargo xtask bump --dry-run

help:
	@echo "Targets: evals gates ci-local ci-local-rust ci-local-parity ci-local-clean clean-stale comment-style comment-style-shrink module-map module-map-init module-map-shrink deps-baseline verify-protection release help"
	@echo ""
	@echo "  evals                  validate skill eval specs"
	@echo "  gates                  run the CI quality-ratchet gates locally"
	@echo "  ci-local               clean-room CI replication in a Linux container"
	@echo "                         (apple container, not docker)"
	@echo "  ci-local-rust          clean-room rust gates (fmt/clippy/test/deny)"
	@echo "  ci-local-parity        clean-room parity gates"
	@echo "  clean-stale            drop rust/target artifacts unused for STALE_DAYS (default 3);"
	@echo "                         run while no build is active"
	@echo "  comment-style          gate long Rust comment/doc blocks against the baseline"
	@echo "                         (ARGS=--json for machine-readable output)"
	@echo "  comment-style-shrink   rewrite the baseline after cleanup; refuses growth"
	@echo "  module-map             gate the module registry against the engine tree"
	@echo "                         (ARGS=--check for the CI mode, --json for machines)"
	@echo "  module-map-init        seed the module debt baseline (first run only)"
	@echo "  module-map-shrink      rewrite the module baseline after cleanup; refuses growth"
	@echo "  deps-baseline          gate external runtime deps against scripts/deps-baseline.json"
	@echo "  verify-protection      maintainer-only main branch protection check"
	@echo "                         (ARGS=--json for machine-readable output)"
	@echo "  release                print the release walkthrough + preview the next bump"
