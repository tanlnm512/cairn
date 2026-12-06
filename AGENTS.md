# Codebase Intelligence System

This workspace uses a local knowledge graph (cairn) for codebase intelligence.
All AI coding agents working in this workspace should use these tools.

## MCP Server

- Name: `cairn` (auto-connected at session start)
- Transport: Streamable HTTP at `http://127.0.0.1:9876/mcp` (one shared
  daemon serves every client; `cairn connect` ensures it is running)
- 26 tools across 4 layers: graph + federation (13), knowledge base + compass (5), memory (2), knowledge docs + wiki (6)
  (`explore` is the recommended first call -- it aggregates the graph layer;
  `ask_compass` is the cross-layer router)

## Shipping a change — MANDATORY workflow (agent trigger)

TRIGGER: the moment you finish editing and are about to commit, push, or open a
PR — STOP and follow the shipping procedure end to end:
`branch → prek run --all-files → conventional commit → push feature branch
→ PR (fill the audit checklist) → watch CI → fix on the same branch → post-merge
cairn update + record_memory`.

Hard rules (do not violate):

- Never push directly to `main` (it skips the PR-title/dependency-review gates and the review layer).
- Never `git commit --no-verify` past a pre-commit failure (that defeats Layer 0; only a human may decide to).
- Commit AND PR title must be conventional: `type(optional-scope): subject` (`feat fix chore docs ci refactor perf test build style revert`).
- Do not skip the PR template's audit checklist — it is the Layer 2-3 review gate.

The explore-first / before-editing / after-task sections below are the *how*;
the procedure above is the path for landing a change, and
`docs/review-checklist.md` is the review gate. CI
(Layers 0-1) enforces the automatable parts; this workflow covers the rest.

## Workflow: explore-first

### For almost any question -- "how does X work", a flow, surveying an area

1. Call `explore(query)` FIRST. It returns matching symbols' verbatim source
   grouped by file, the call paths between them (including ambiguous dispatch
   hops), and a blast-radius summary -- one call, one answer.
2. Reach for the specific tools only to drill down when `explore` is thin:
   - `ask_compass(query)` -- cross-layer routing (graph + wiki + compass + memory)
   - `get_callers` / `get_callees` / `impact_analysis` -- deeper call-graph traversal
   - `search_knowledge` / `recall_memory` -- knowledge-layer questions `explore` doesn't cover

### When to escalate beyond explore (one trigger per tool)

`explore` makes three trade-offs by design. Escalate only when you hit a limit:

| explore's limit | You need... | Escalate to |
| ----------------- | ------------- | ------------- |
| Blast radius is depth-2 only | Recursive callers (breaking change) | `impact_analysis(name)` + `cross_repo_deps(repo)` |
| Neighborhood is unordered | Execution order (what runs when) | `trace_flow(entry)` |
| Results are pure L1 structural | Why/decisions/wiki/tribal knowledge | `ask_compass(query)` or `recall_memory(query)` |
| FTS5 seeds are token-based | Meaning-based match (synonyms) | `semantic_search(query)` |

Escalations are additive -- call them *after* `explore` to go deeper, not
instead of it. `explore` already gave you the seed names and file locations
the escalation tools need.

### Before editing a file, ALWAYS

1. Call `ask_compass(file_path="<path>")` to load compass + memory context
2. Call `find_definition` for any symbol you need to understand
3. Call `get_callers` to understand who depends on what you are changing (within-repo)
4. Call `cross_repo_deps(repo_name)` for cross-repo blast radius
5. Call `impact_analysis(symbol_name)` if making breaking changes (within-repo recursive)
6. Creating or moving an engine source file? Add it to its owning module in
   `docs/modules/modules.json` first (`cargo xtask module-map --check` fails
   on unregistered files; see `docs/modules/index.md`)

### Resolution-aware querying (precise vs fuzzy)

`get_callers`, `get_callees`, and `impact_analysis` default to **precise**:
they only follow edges the resolver could pin to exactly one definition.

- **Empty precise result ≠ "no callers".** It means "no *resolvable* callers."
  Before concluding a symbol is unused, retry with `fuzzy=True`.
- **Precise is ground truth for blast radius** — not inflated by name collisions.
- **Fuzzy is a candidate list, not truth** — verify each against actual code.
  A fuzzy result for `invoke` can span 200+ sites across repos/languages that
  merely share the name.
- **`resolution` label:** `exact` = trusted; `ambiguous` = multiple candidates,
  resolver declined to guess; `unresolved` = external/stdlib.

When precise is right: impact, refactoring, signature changes.
When fuzzy is right: auditing, dead-code hunting, exploring unfamiliar code.

### When you need architectural context

- Call `get_compass(module_name)` for a 25-35 line navigation guide
- Call `search_knowledge(query, type_filter="Wiki")` for feature/architecture documentation

### When you need past decisions

- Call `recall_memory(query)` -- lexical matching over titles and bodies,
  broadened when thin, with a semantic leg fused in. Symbol and title tokens
  rank best; multi-token and natural-language queries also work.

### After completing a task, ALWAYS

1. Run `cairn update` to refresh the graph with your changes
2. If the task touched a performance or fallback path, run `cairn doctor`
   (exit 0 = PASS/WARN, 1 = at least one FAIL). On a non-zero exit, a
   degradation is active — record it as `record_memory(type="mistake")` and fix
   it before shipping.
3. Call `record_memory` for any learnings:
   - type="decision" for architectural choices made
   - type="pattern" for reusable code patterns discovered
   - type="mistake" for errors others should avoid
   - type="workaround" for non-obvious solutions used
4. Set confidence (0.0-1.0) based on how sure you are
5. If the task created, moved, or deleted engine source files, run
   `cargo xtask module-map --check` and land any registry/baseline/map updates
   in the same change (shrinking the baseline is always welcome)

## PR review (the audit gate)

Before requesting or approving review on a PR (feature, improvement, or bugfix),
follow `docs/review-checklist.md`. It uses cairn's own tools to verify, for
every change:

- **Blast radius** — `explore` + `impact_analysis` (and `cross_repo_deps` for
  public-API changes) on changed symbols.
- **Layering** — `ask_compass` on changed files against the documented architecture.
- **Post-task hygiene** — that `cairn update` and `record_memory` (above) actually
  ran, not just were claimed.

The PR template (`.github/PULL_REQUEST_TEMPLATE.md`) carries the author
checklist; `docs/review-checklist.md` is the procedure behind each box.
Layers 0-1 (pre-commit + CI: tests, cargo-deny, PR-title, dependency-review) are automated;
this is the human/agent layer that catches what they can't.

## Comment, doc, and log style (mandatory, all files)

Applies to code comments, docstrings, logging, markdown, and CHANGELOG entries.

- **Minimal docstrings (1-line default)**:
  - Module and class docstrings MUST be 1 line: `"""<One-sentence purpose/contract>."""`.
  - Function and method docstrings: 1 line stating behavior, arguments, and return contract.
    Expand to 2–3 lines only when signature complexity strictly requires it.
  - Never generate multi-paragraph docstrings, route catalogs, dependency wiring mechanics,
    or internal execution recipes.
- **Minimal comments**:
  - Do NOT write commentary paragraphs, design essays, or pre-class/pre-function rationale blocks.
  - Use only short section dividers (e.g. `# --- Section ---`) or single-line constraint notes where strictly necessary.
- **No decision logs in code**:
  - Zero rationale narratives, review findings, design justifications, or "why this changed / why we chose X" prose.
  - Architectural decisions go to cairn memory (`record_memory`), NEVER into code, comments, or docstrings.
- **Minimal, non-verbose logging**:
  - Do not generate noisy, chatty, or redundant log statements.
  - Log only essential operational transitions and faults at appropriate levels (`DEBUG` for trace, `INFO` for lifecycle milestones, `WARNING`/`ERROR` for faults).
- **No history**:
  - No dates, PR numbers, task IDs (`task T19`), spec sections (`spec §3`), version references, "previously", "used to", or incident stories.
- **Anti-stale**:
  - No enumerations or examples that rot (line numbers, version-specific names, workspace-specific paths) — reference the code or a query instead.
- **Contract only**:
  - State what the code/doc is or does, never its backstory.

### Before Adding a Test

- A test must protect observable behavior, a contract, or a credible regression. Use the smallest test that reliably proves it.
- Not every change needs a new test. Skip tests that only mirror small, reversible implementation changes; renames, copy, config, docs, and pure refactors usually need none. Cover only the paths the change puts at risk, not every failure or edge case.
- Each contract has one owner test at the strongest boundary. Prefer extending an existing case or table over a near-duplicate test; avoid combinatorial matrices.
- Do not create exports, wrappers, or seams that only tests use.
- Bug fixes: the regression test must fail on the pre-fix code for the intended reason.

## Reuse before writing new code (mandatory)

- Before adding a function, search for an existing one with the same behavior
  (`search_symbols` / `explore`; CLI fallback: `cairn def`) and reuse or
  extend it.
- Two or more call sites with duplicated logic get one shared helper;
  per-caller contract differences are documented at the helper.
- Add a new function only when no existing one satisfies the caller.

## Flow reference (docs/flows/)

- Business flows carry stable IDs F1–F9 (`docs/flows/index.md`).
- PR descriptions name affected flows (e.g. `flows: F2, F7`); pull the flow's
  section from `docs/flows/business-flows.md` when reviewing.
- Tests may tag their flow (`// F#`); `cargo xtask flow-coverage` regenerates
  `docs/flows/coverage.md` — run it when tests are added or removed and commit
  the result (the quality-ratchet CI job fails on a stale table; unclassified
  test files are warned about as new-flow-or-misnamed-test candidates).

## Dead code and stale-data hygiene (mandatory)

Dead surface and stale mentions do not accumulate; every rule below is
checked at review:

- **Every pub item names a caller**: a `pub` fn/const/re-export with zero
  in-workspace callers must not ship; thin wrapper or `pub use`-only modules
  follow the same rule. Before deleting, verify with `get_callers` (fuzzy for
  common names) — an empty precise result is "unproven", not "unused".
- **Env knobs need a setter or a doc row**: a `CAIRN_*` variable read in code
  is either set somewhere in the repo or listed in README's env table;
  neither means dead surface — remove the read.
- **Allow-annotations name their consumer**: `#[allow(dead_code)]` may stand
  only where a live consumer exists (Drop side effects, shared test modules).
  When the consumer disappears, delete the attribute or the item with it.
- **Fixtures die with their feature**: removing a feature, command, or engine
  removes its fixtures, provision scripts, and golden corpora in the same
  change. A fixture no test materializes is dead weight; git history is the
  archive, not the tree.
- **One harness per contract**: shared golden/normalizer helpers live in a
  per-crate `tests/common/mod.rs` or the existing table-driven test;
  copy-pasting a harness into a new test file is a review-blocking finding.
  Prefer table-driven rows over near-duplicate test functions, and make every
  assert capable of failing.
- **Single owner replay per golden fixture**: the test that owns a fixture is
  the layer that owns the logic (in-process over the transport layer); the
  server layer only adds its own replay when it asserts wire behavior nothing
  else covers.
- **Deletions update every mention**: removing a file, command, feature, env
  knob, or CI behavior updates README, `docs/`, SECURITY.md, workflows,
  `specs/context/`, and config files that name it, in the same change.
  `rg` the deleted name before committing; CHANGELOG history is exempt.
- **Delivered specs follow the removal policy**: a spec whose task list says
  delivered is `rm -rf`'d (INDEX.md row included) in the landing PR — never
  left in-tree as a draft.

## Tool Quirks (empirically verified)

| Tool | Behavior | Workaround |
| ------ | ---------- | ------------ |
| `ask_compass` | Routes correctly but returns empty body skeletons when wiki/compass coverage is thin. | Drill down with the specific layer tool; don't treat empty response as "no info exists". |
| `recall_memory` | Multi-token lexical matching, with a semantic fallback when lexical search comes up empty. | Natural-language and multi-token queries ("backoff retry policy") work, not just single symbol tokens. |
| `impact_analysis` | Within-repo by default, but includes cross-repo consumer reach in its output. Precise mode only follows resolved edges, so common names can under-report. | Pair with `cross_repo_deps(repo)` for the full picture. Use `fuzzy=True` when precise impact looks suspiciously small for a widely-used symbol. |
| `search_symbols` | FTS5 + phrase splitting handles underscored tokens (`*core_ui_v4*` matches). Substring and camelCase patterns also match via a LIKE-based pass (the FTS5 `*` wildcard is prefix-only and the tokenizer doesn't split camelCase, so non-prefix queries fall back to LIKE). | Wildcards and substring queries both work, on underscored and camelCase names. |
| `get_callers`/`impact_analysis` on a Kotlin class invoked via `operator fun invoke` | Bare calls of the standard Android UseCase idiom (`someUseCase(params)` against a DI-injected property) resolve to the callee's declared type. | Both bare `someUseCase(params)` and explicit-receiver `this.someUseCase(params)` shapes retarget correctly (regression-tested). |
| `get_callers`/`impact_analysis` on a store that indexes vendored or fixture code | Fuzzy name queries can explode with vendor or fixture symbols (hundreds of hits). This repository keeps the vendored dashboard chunks and the `rust/golden/` corpora out of its own index through its `cairn.json`. | Exclude such directories in the workspace `cairn.json`; where they stay indexed, filter fuzzy results by path against them. Precise resolution is unaffected. |
| `semantic_search` | Defaults to RRF fusion (BM25 + vector, `CAIRN_FUSION=1` default): the returned `score` is a rank-fusion number (~0.01-0.02), not cosine similarity, regardless of the `threshold` argument. Real cosine scores (0.3-0.6+ for genuinely on-topic hits from an embeddings-server backend) only show when fusion is off. | Rank order is meaningful either way. Set `CAIRN_FUSION=0` if you need the score to reflect actual match strength (e.g. deciding how confident a hit is), not just relative order. |
| `ann_backend_enabled` | On by default: `CAIRN_ANN_BACKEND` unset resolves to `sqlite-vec` (statically linked into the binary). | Set `CAIRN_ANN_BACKEND=off` to force the brute-force scan. |

## LLM Task Queue (agent-decoupled synthesis)

Cairn never calls an LLM directly. To generate compass/wiki with LLM quality:

- `cairn task list --status pending` -- see queued work
- `cairn task show <id>` -> `cairn task claim <id>` -> `cairn task complete <id> --result-file <path>`
- The deterministic critic fact-checks every result; only graph-verified files/symbols allowed.

## Wiki (architecture documentation)

`cairn wiki generate --llm` queues page-writing tasks (a catalog refinement
task first with `--refine-catalog`); work them through the task queue:

- `cairn task claim <id> --as <your-id>` -> write the page -> `cairn task complete <id> --as <your-id> --result-file <path>`;
  the result body must end with a `## Sources` footer -- the deterministic critic
  fact-checks it against the graph before the page is promoted.
- `cairn wiki status` -- per-page state, derived at read time (planned / queued / in-progress / promoted / failed / dropped) with counts
- `cairn wiki retry` -- re-queue failed pages as fresh task chains
- `cairn wiki export --dir DIR` -- write every promoted page out as markdown
- `cairn wiki enrich [<page-id>]` -- queue an append-only extension of a promoted page
Consume the pages through the router: `ask_compass` reads wiki alongside
graph/compass/memory; `search_knowledge(query, type_filter="Wiki")` queries pages directly.

## CLI Fallback (if MCP tools are unavailable)

Every install channel runs the same `cairn` engine binary — PyPI (`cairn-intel`),
the release installer (`scripts/install.sh`), `cargo binstall`, `cargo install`,
or a release tarball. It serves this fallback against the workspace store directly:

- `cairn def <symbol>` -- find definition
- `cairn callers <symbol>` / `cairn callees <symbol>` -- who calls this / what it calls
  (precise by default; `--fuzzy` adds name-matched sites)
- `cairn search <pattern>` -- symbol search (FTS5, `*` wildcards)
- `cairn impact <symbol>` -- what breaks if changed (within-repo)
- `cairn deps <repo>` -- cross-repo dependency map
- `cairn federated-search "QUERY"` -- cross-store search with per-repo attribution
- `cairn pack --task "<text>" --budget <N>` -- one-shot token-budgeted context block
- `cairn taint --from <src> --to <sink>` -- taint path trace over precise edges
- `cairn ask "<question>"` -- natural-language routing across graph/wiki/compass/memory
  (`--all-repos` fans out across registered stores)
- `cairn context <file>` -- compass + memory + wiki context for a file
- `cairn review --base <ref>` -- diff review pack (`--pre-submit` memory guard;
  `--capture-event <file>` comment capture)
- `cairn memory record <type> "<title>"` -- capture a learning
- `cairn memory share/check/timeline` -- multi-agent sharing, overlap check,
  per-symbol history; `memory search --as-of <date>` for point-in-time recall

`cairn --help` and `cairn <command> --help` are authoritative; the deep
reference is `docs/cli-reference.md`.

## Knowledge Files

The active OKF bundle is `<store>/.knowledge/` (see `cairn config --json`).
Bundle paths:

- `compass/` -- module navigation guides (25-35 lines each)
- `wiki/` -- architectural documentation
- `memory/tribal/` -- past decisions, patterns, mistakes
- `memory/raw/` -- ephemeral captures (do not read)
- `memory/drafts/` -- awaiting quality review (do not read)

You can read these files directly when MCP is unavailable.
