# Cairn: Golden Rules (avoid wasted tool calls)

SKILL.md carries a condensed, one-line version of each rule for quick
reference. This file has the full rationale, examples, and workarounds --
come here when the condensed version isn't enough to act correctly.

These rules prevent the most common failure modes: silent empty results, noisy
fan-out, stale data, and misinterpretation of what tools can and cannot do.

## Rule 1 — Resolve to a unique qualified name before calling nav tools

`get_callers`, `get_callees`, and `impact_analysis` take a bare `name` string
and rely on the resolver's 5-tier strategy (same-file → import-aware →
same-repo → global → ambiguous). If the name is ambiguous or doesn't match a
symbol exactly, `impact_analysis` gives you `[]` — a **silent empty result**
with no explanation. `get_callers`/`get_callees` auto-retry fuzzy when the
precise pass is empty (`get_callers` only when it has no `Inferred` rows
either) and label the rows as name-match candidates — still candidates to
verify, not a resolved name, so resolve first anyway.

**Do this first:**
```
search("PaymentProcessor", scope="code", mode="keyword", kind="class")
    →  xyz.be.customer.networking.PaymentProcessor
```
**Then call nav tools with that qualified name.**

`find_definition` has a built-in 3-step fallback (exact name → qualified name →
substring LIKE) so it works as a shortcut when you're fairly confident in the
name — but it can return up to 50 results on substring match, which is noisy.
`search` with `scope="code"`, which lists exact names first and takes a `kind`
filter, is the safer entry point.

## Rule 2 — One question = one call (no fan-out, no fixed chain)

Never fire several tools in parallel for the same question, and don't run a
fixed sequence "just in case". `explore` is the one-call aggregator: word
search → 1-hop callers+callees → verbatim source → depth-2 blast radius →
ambiguous dispatch hops. Each extra call costs a round trip and its output
stays in context for the rest of the session.

A second call is right only when the first one's output asks for it:

```
explore(symbol)                  →  enough for most edits
  └ public signature/contract changes and the blast radius is wider than explore named?
       get_callers(names=[...])  →  the next hop, by name
       impact_analysis(symbol)   →  count per depth + affected tests
         └ several repos indexed and its Cross-repo: line names consumers?
              cross_repo_deps(repo)                     [Rule 9]
```

## Rule 3 — search is the one entry point for discovery

`search` returns one ranked list over code, documents and memories; `scope`
narrows the layers (`code`, `docs`, `memory`, `all`).

Code is always matched **by words**, never by meaning: several words are matched
one by one in symbol names, qualified names, file paths and doc comments, so
"delete article" finds `deleteArticle`. A partial name or a `*` wildcard is the
reliable first step to the exact symbol. Its `mode` picks how documents and
memories are ranked:

- `hybrid` (the default) ranks them by words and by meaning (synonyms,
  paraphrases).
- `keyword` ranks them by words only.
- `semantic` ranks them by meaning only and searches no code: with
  `scope="code"` it is an error.

The `explore` tool seeds from the same word search over code.

## Rule 4 — MCP answers do not check freshness; CLI reads do

The MCP daemon answers from the graph as last indexed. It runs no freshness
catch-up at boot, no per-query drift probe and prints no per-file staleness
banner; only a repository an interrupted build left marked `building` is
named in one.

CLI reads (`cairn def`, `cairn callers`, `cairn impact`, `cairn story`, ...)
probe the indexed files for size/mtime drift before answering and reindex the
drifted ones (`--no-refresh` or `CAIRN_NO_REFRESH=1` skips it); when they
cannot, they print a `Stale graph:` line naming the files.

The `post_edit` hook re-indexes each file the agent edits. Changes that
arrive another way (a pull, a branch switch, codegen) need `cairn update`;
the daemon sees the result without a restart. There is **no MCP tool for
index status**: `cairn stats` from the CLI.

## Rule 5 — Inheritance edges are limited by tree-sitter parsing; don't retry

Inheritance edges (`extends`/`implements`) are only as good as what tree-sitter
emits. This works well for **Kotlin/Java** (class/interface/enum edges are
reliable). For **TypeScript** (structural typing, generic interfaces),
**Python** (dynamic inheritance, mixins), and **Swift** (protocol conformance),
expect empty or incomplete results. This is a parser-level limitation, not a
resolver bug.

**Don't retry** inheritance lookups for these languages. Use `explore` or
`search` for conceptual type relationships instead.

## Rule 6 — impact_analysis needs specific names; guard against response blowups

`impact_analysis` traverses callers recursively by name. Common names like
`get`, `create`, `handle`, `render`, or lifecycle methods like `onCreate` match
dozens to thousands of symbols across repos and produce noisy, bloated
results — large enough to trigger a client-side "large MCP response" warning.

- Use a **specific qualified name** (`PaymentProcessor.create`, not `create`)
- For public symbols, prefer the CLI path — `cairn impact <symbol> --guard`
  (see below) or `cairn dataflow lookup <symbol>` for the precomputed
  dataflow index
- For leaf/utility functions, skip `impact_analysis` entirely and use
  `get_callers` directly for the single hop you need
- If the symbol is reached through a common/lifecycle method name
  (`onCreate`, `init*`, `render`) and the result balloons past ~100 impacted
  symbols, treat it as a name-collision artifact, not real blast radius —
  cap `depth<=2`, note the collision, and don't paste the raw count into a
  report.
- **Use `cairn impact <symbol> --guard`** instead of calling the raw tool
  when you're unsure whether a name is "common enough" to explode. It runs
  the same query, inspects the `cycles` field the resolver already returns,
  and prints a clear collision warning (with a `cairn dataflow lookup` fallback)
  instead of a misleading total. See `evals/rule06-impact-common-name.md` for
  the exact failure this guards against.

## Rule 7 — explore before search for structural questions

`explore` is deterministic — no dependency on compass/wiki coverage. It always
returns concrete results: source spans, call paths, blast radius, ambiguous
dispatch hops. Documents, decisions and memories linked to that code are under
**Knowledge**.

`search` ranks text — symbol names, documents, memories — and does not walk
the call graph. Its docs and memory layers are only as good as the workspace's
wiki, compass, document and memory coverage; when coverage is thin they return
little.

**For "how does X work" / "what calls Y":** `explore` first.
**For business context, past decisions, tribal knowledge:**
`search(query, scope="memory")` or `search(query, scope="docs")` first.

## Rule 8 — Precise first, fuzzy retry; never the reverse

`get_callers`, `get_callees`, and `impact_analysis` default to **precise**
mode (only resolved edges). Empty precise result ≠ "no callers" — it means
"no *resolvable* callers."

1. Always start with precise (default)
2. If empty or suspiciously small for a widely-used symbol → retry `fuzzy=true`
3. Never start with fuzzy — it inflates results with name collisions

Precise is ground truth for refactoring. Fuzzy is a hypothesis generator for
auditing and dead-code hunting.

## Rule 9 — cross_repo_deps only when the workspace spans several repos

`impact_analysis` traverses callers **within one repo**; its `Cross-repo:`
line names the repos that depend on that repo. In a single-repo workspace
there is nothing more to find, so `cross_repo_deps` is a wasted call.

When the workspace indexes several repos (`repo_map` or `cairn status`
lists them) and the symbol is consumed across a repo boundary, pair them:
```
impact_analysis(symbol)     →  within-repo recursive caller chain
cross_repo_deps(repo)       →  which repos import from yours
```
`cross_repo_deps` takes the repo id, not the symbol, and maps imports at
repo level; it does not resolve call sites. Report both halves, or say
explicitly that no repo depends on it.

## Rule 10 — Mutations via CLI, reads via MCP

Graph mutations and dangerous bulk operations are **CLI-only by design**:
- `cairn update` / `cairn build` — refresh graph
- `cairn stats` — index status
- `cairn dataflow build` — rebuild precomputed dataflow
- `cairn task claim/complete` — LLM task processing
- `cairn memory purge --dry-run` — bulk delete
- `cairn knowledge remove <doc_id>` — delete a knowledge document
- `cairn wiki generate --llm` — plan the wiki and queue page tasks

MCP tools are read-only for L1 (graph) and narrowly scoped for L4/L5 writes
(individual memory/knowledge CRUD). Never try to bulk-delete or rebuild the
graph through MCP tools.

Exception: `generate_flow` is an MCP write that creates a `compass/flow-*`
doc (critic-gated) — the one generation tool available without the CLI. Use
it when you need to document a flow mid-session without switching to the CLI.

## Rule 11 — A story goes through trace_flow(story); record only what the user confirms

Story text, a requirement or acceptance criteria — pasted, or read from a file
the user names; cairn never fetches tickets — goes to
`trace_flow(story="<text>")` as given. It returns the entry, numbered steps
with `file:line`, a diagram and a verdict per criterion in one call; tracing
the same flow by hand with `explore`, Grep and reads costs several times the
tokens and has no criterion check.

`record_memory(type="flow", body=<story text>)` stores the traced flow as
confirmed, and later matching stories answer from it. Record it only after the
user agrees with the flow: an unconfirmed flow would answer future checks with
an unreviewed entry. A read-only agent (`flow-analyst`) never records; it
returns the call for the main agent to make once the user approves.
