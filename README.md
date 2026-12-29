<div align="center">
  <img src="https://raw.githubusercontent.com/tanlnm512/cairn/main/docs/assets/logo/cairn-mark.svg" alt="cairn — five stones, five layers" width="180">
</div>

# cairn

> **Verifiable codebase memory for AI agents** — a structural graph + compass + wiki + tribal memory, all local, all traceable to source.

<div align="center">

The precise call graph, without the guesswork · every answer re-derivable from local data · 100% local SQLite, no network calls by default · LLM never in the query path

</div>

[![License: MIT](https://img.shields.io/github/license/tanlnm512/cairn)](LICENSE)
[![PyPI](https://img.shields.io/pypi/v/cairn-intel)](https://pypi.org/project/cairn-intel/)
[![GitHub Release](https://img.shields.io/github/v/release/tanlnm512/cairn)](https://github.com/tanlnm512/cairn/releases)
[![CI](https://img.shields.io/github/actions/workflow/status/tanlnm512/cairn/ci.yml?branch=main&label=CI)](https://github.com/tanlnm512/cairn/actions/workflows/ci.yml)

cairn parses your repos with tree-sitter into a **resolution-labeled structural
graph** (15 languages), fuses it with **code-grounded tribal memory**, compass,
and wiki, and serves all of it through one MCP server (19 tools) + a `cairn`
CLI — a single static Rust binary. The product is a **verification contract**:
every `exact` edge is actually resolved, every symbol in a synthesized doc is
graph-verified by a deterministic critic, and the LLM never sits in the query
path.

## Contents

- [Get Started](#get-started)
- [Language Support](#language-support)
- [Why cairn?](#why-cairn)
- [Key Features](#key-features)
- [How It Works](#how-it-works)
- [Self-demo](#self-demo)
- [CLI Reference](#cli-reference)
- [MCP Tools](#mcp-tools)
- [Configuration](#configuration)
- [Supported Platforms & Agents](#supported-platforms--agents)
- [Documentation](#documentation)
- [Troubleshooting](#troubleshooting)
- [Development](#development)
- [Dependency Licenses](#dependency-licenses)
- [Status](#status) · [License](#license)

## Get Started

### 1. Install `cairn`

Pick whichever channel fits your setup — every channel installs the exact same
static `cairn` binary (no runtime dependencies).

**Option A — Standalone installer (macOS / Linux / Git Bash, no Python or Rust needed):**

```bash
curl -LsSf https://raw.githubusercontent.com/tanlnm512/cairn/main/scripts/install.sh | sh
```

Installs into `~/.local/bin` (override with `--install-dir DIR`, or pin a tag
with `-s -- --version X.Y.Z`).

**Option B — PyPI (`uv` / `pipx` / `pip`, macOS / Linux / Windows):**

```bash
uv tool install cairn-intel      # recommended
# or: pipx install cairn-intel
# or: pip install cairn-intel
```

**Option C — Cargo or manual download:**

<details>
<summary>Cargo (<code>cargo-binstall</code> / source) and manual tarball instructions</summary>

Requires a [Rust toolchain](https://rustup.rs) (always pass `--git`; the
`cairn-cli` crate on crates.io is an unrelated project):

```bash
cargo binstall --git https://github.com/tanlnm512/cairn cairn-cli  # prebuilt binary
cargo install --git https://github.com/tanlnm512/cairn cairn-cli   # build from source
./scripts/install.sh                                               # build from local clone
```

Or download a tarball directly (`aarch64` / `x86_64` macOS, static musl Linux,
`x86_64` Windows) from the
[releases page](https://github.com/tanlnm512/cairn/releases) and place `cairn`
on your `PATH`.

</details>

Verify your install:

```bash
cairn --version
```

Upgrade anytime with `cairn upgrade` — it detects how the running binary was
installed (installer, uv, pipx, pip, or cargo) and runs the matching command.
Manual fallbacks: `uv tool upgrade cairn-intel`, `pipx upgrade cairn-intel`,
re-running the standalone installer (`curl ... | sh`), or
`cargo binstall --git https://github.com/tanlnm512/cairn cairn-cli`.

### 2. Wire up your AI agent(s)

```bash
cairn install-agents
```

Detects installed AI clients (Claude Code, Cursor, ZCode, Droid, opencode, agy,
kilo, omp), shows what is already wired, and prompts for scope: `workspace`
(per-project `./.claude/`, `./.cursor/` …) or `global` (`~/.claude/` — every
project inherits it). Non-interactive: `cairn install-agents --yes --scope
global`. Manual wiring is one JSON block (`cairn connect` starts the daemon if
it isn't running; `install-agents` writes this with your generated key):

```json
{ "mcpServers": { "cairn": { "type": "http", "url": "http://127.0.0.1:9876/mcp", "headers": { "Authorization": "Bearer <key>" } } } }
```

Claude Desktop has no URL MCP surface and is reported unsupported.

After `cairn upgrade`, refresh the installed skill, commands and agents with
`cairn install-agents --refresh` (add `--all-workspaces` for every indexed
workspace). It updates the files cairn wrote, removes ones it no longer ships,
and keeps any you edited (`--force` overwrites them); `cairn doctor` and the
Claude Code session-start hook say when a refresh is due.

The install writes a short routing table into `CLAUDE.md` / `AGENTS.md`
(`explore` for how-it-works, what-breaks and business-rule questions,
`trace_flow` for stories), the `cairn` skill, the slash commands
(`/cairn-prep`, `/cairn-story`, `/cairn-ship`, `/cairn-refresh`,
`/cairn-audit`) and one read-only `flow-analyst` subagent that traces a
story or a rule across the graph. Cairn never fetches tickets: paste the story
text or pass a file.

### 3. Index your repository

```bash
cd /path/to/your/project
cairn init           # register workspace + build the graph (~4s on cairn itself)
```

To check first what will be indexed, run `cairn census`: it prints a preview and
creates no index. Already registered? Run `cairn index` for a full rebuild that
shows each step (`cairn build` gives the same graph), or `cairn update` for
an incremental git-diff reindex. `cairn install-agents` wires a `post_edit`
agent hook (`cairn hooks run post_edit`) and, for Claude Code, a `pre_search`
hook that points a symbol or feature-phrase `Grep`/`Glob` at `cairn def` /
`cairn story` without blocking it, and `cairn hooks install` (or
`install-agents --git-hooks`) adds post-commit and post-checkout git hooks so
the graph stays fresh automatically. `docx` and PDF ingestion run natively in
the binary.

**Uninstall** — `cairn uninstall` removes agent wiring, hooks, and the graph
store; `--dry-run` previews the scope; `cairn uninstall-agents` only removes
client configs.

## Language Support

Fifteen languages, one uniform contract: definitions, call edges (labeled
`exact` / `ambiguous` / `unresolved`), references, and inheritance wherever the
grammar carries them. `.h` headers are sniffed to Objective-C / C++ / C.

| Language | Extensions | Status |
|----------|------------|--------|
| Kotlin | `.kt` | Full |
| Java | `.java` | Full |
| Swift | `.swift` | Full |
| TypeScript | `.ts` `.tsx` `.mts` `.cts` | Full · JSX component refs tracked · calls resolved by declared type, NestJS routes |
| JavaScript | `.js` `.jsx` `.mjs` `.cjs` | Full · React `<Comp/>` JSX refs tracked as references edges · calls on `new` instances resolved by type |
| Python | `.py` | Full |
| Go | `.go` | Full |
| Dart | `.dart` | Full |
| Objective-C | `.m` `.mm` | Full · `.h` sniffed |
| PHP | `.php` `.phtml` `.php3`-`5` | Full (pure-PHP grammar, no HTML mixing) |
| Ruby | `.rb` `.rbw` | Full |
| C# | `.cs` `.csx` | Full |
| C | `.c` | Full · `.h` sniffed |
| C++ | `.cpp` `.cc` `.cxx` `.hpp` | Full · `.h` sniffed |
| Rust | `.rs` | Generic tier · pinned grammar; calls resolve within a file, through `self` / `Self::` / `Type::`, and through `use` and module paths, the rest stay `unresolved` |

The remaining Rust call edges (method calls on a value, re-exported or
glob-imported functions, `self::` / `super::` paths) can be upgraded to `exact` by importing a compiler-grade
SCIP index (`cairn import-scip`, or a `cairn.json` `scip` key) — see the SCIP
overlay in [docs/architecture-diagrams.md](docs/architecture-diagrams.md).

Not indexed (yet): Vue / Svelte single-file components, CSS, HTML. Details:
[docs/indexing.md](docs/indexing.md).

## Why cairn?

A code graph alone is commoditized — several tools index symbols and call
edges. Generic agent memory is ungrounded — it lets an LLM silently rewrite
what it "remembers." cairn is the narrow intersection: a structural graph
**fused with code-grounded memory, where every output is traceable to source
and every synthesized doc is fact-checked before it lands.**

Three promises cairn can machine-check — and does, in CI, on cairn's own code:

1. **Every `exact` edge is actually resolved.** The resolver pins each edge to
   one definition before labeling it `exact` (`target_id IS NOT NULL`); an
   invariant test guards this on every build.
2. **Every symbol in a compass / wiki / memory doc exists in the graph.** A
   deterministic critic fact-checks every LLM-synthesized doc against the graph
   before it is written; hallucinated references are rejected or flagged.
3. **Every answer is re-derivable from local data.** cairn never calls an LLM
   in the query path — the LLM stays on a task queue behind the critic gate, so
   outputs are verifiable, not probabilistic.

**Resolution labels are the evidence for promise #1.** Every code graph can
tell you "who calls this." cairn tells you **whether to trust the answer**:
`exact` (pinned to one definition — trusted), `ambiguous` (multiple
candidates; the resolver declined to guess), `unresolved` (external / stdlib).
Graph tools default to precise mode — only `exact` edges — so blast radius is
never inflated by name collisions:

```bash
cairn impact invoke              # precise (default): real callers only — ground truth
cairn impact invoke --fuzzy      # candidate list (name matches), each labelled unverified
```

For common names, most of the fuzzy list is name-collision noise that precise
mode excludes. An empty precise result means "no *resolvable* callers," not
"unused" — retry with `--fuzzy` before concluding a symbol is dead. And
`explore` surfaces `ambiguous` dispatch hops — polymorphism that grep
fundamentally cannot see.

In TypeScript and JavaScript, a call through an interface or abstract class has
no single exact target. `callers`, `impact`, `explore` and `story` list each
implementation that may run as **inferred**, with its reason, apart from the
precise rows. Limits: [docs/indexing.md](docs/indexing.md#declared-types-routes-and-inferred-links).

### Honest trade-offs

- **Code is searched by words, not by meaning.** `search`, `explore` and
  `pack` find a symbol by the words in its name, path or doc comment, so
  describe it in the words the code would use.
- **Semantic retrieval is mid-band and needs real vectors from somewhere.** It
  covers documents, knowledge and memories only. The default binary ships no
  local inference: the default backend is a dep-free hash embedder
  (token-overlap vectors; `cairn doctor` warns while it is active). For
  bge-m3-class vectors either point `CAIRN_EMBED_BACKEND` at a local
  OpenAI-compatible embeddings server (`omlx`, `ollama`, or `server` +
  `CAIRN_EMBED_BASE_URL`) with no model download inside cairn, or install a
  `local-embed` feature build (`cargo install --git
  https://github.com/tanlnm512/cairn --features local-embed cairn-cli`) and
  run `CAIRN_EMBED_BACKEND=native cairn embed --download-model` once for
  in-process bge-m3 with zero infrastructure.
- **Synthesized docs need an LLM pass.** Compass/wiki generation runs through
  the task queue (`cairn task`) with the critic gate — deterministic, but it
  won't happen purely locally without any model access.

## Key Features

- **One search** — `cairn search "QUERY"` (MCP: `search`) ranks code,
  documents and memories in one list: `--mode hybrid|semantic|keyword`
  picks the ranking, `--scope code|docs|memory|all` the layers, and every
  hit names its layer and a stable id. Code is found by words ("delete
  article" finds `deleteArticle`); documents and memories by words and by
  meaning. Accepted answers come first, and recorded tribal memories lift the
  code hits they reference, naming the memory behind each lift.
- **Surgical context** — `explore(query)` returns matching symbols' verbatim
  source, the call paths between them, a blast-radius summary and the linked
  documents and decisions in one round trip. The recommended first call for
  agents.
- **Trust-labeled blast radius** — precise mode follows only resolved edges;
  `--fuzzy` gives an explicitly-labelled candidate list for auditing and
  dead-code hunts.
- **Cross-repo reach** — `cross_repo_deps(repo)` maps who consumes your public
  API across registered repos; `impact_analysis` reports consumer reach.
- **Code-grounded memory** — decisions / patterns / mistakes / workarounds,
  symbol-keyed, recalled alongside graph results; promotion and decay
  lifecycles keep it honest. What the session-end hook captures is held as
  drafts that recall never returns; `cairn memory review` keeps or drops them
  (the session-start hook asks), and unreviewed drafts expire after 14 days. Bi-temporal semantics: every memory carries a
  validity interval, `--as-of <date>` recall answers point-in-time queries,
  renamed/removed symbols auto-expire their memories (successor-linked, never
  deleted), and `cairn memory timeline <symbol>` shows the history.
- **Closed review loop** — `cairn review` builds diff-scoped review packs
  (blast radius + memories + compass + wiki), guards pre-submit against
  recorded mistakes, and captures resolved review comments as new memories;
  the bundled advisory GitHub Action posts findings on every PR.
- **One-shot context packs** — `cairn pack --task "<text>" --budget <tokens>`
  emits a single token-budgeted context block (ranked sources, blast lines,
  compass, memories); deterministic, offline, no LLM. Measured fit-rate 1.00
  at 99.7% token reduction vs a grep baseline.
- **Story to flow** — `cairn story` (MCP: `trace_flow` with `story`) takes
  a pasted user story, picks the route or function that implements it, and
  returns numbered steps with `file:line` links, a Mermaid diagram and a
  found / not-found / unclear verdict per acceptance criterion; deterministic,
  no LLM. `cairn term add Bulletin --code article` teaches it the words your
  team uses where the code uses others. `--confirm` (MCP: `record_memory` type=flow) keeps the flow with its
  story, and a matching story, `explore` or `search` query answers from
  it until a symbol it names changes. `cairn story --recheck` re-runs every
  confirmed story against the current code (unchanged, changed, drifted or
  broken), and each confirmed flow is rendered as a `cairn-flow-<slug>` skill
  that follows the code. `cargo xtask flow-bench` measures both.
- **Cross-repo federation** — `cairn search --scope code --all-stores`
  (MCP: `search` with `all_stores=true`) merges code results across every
  registered workspace store with per-repo attribution; unavailable stores
  are named, never skipped.
- **Docs as first-class knowledge** — `cairn knowledge import` is the way in
  for markdown / PDF / DOCX as searchable document pages; with `--type` it
  stores the markdown files of a folder as typed knowledge documents, and with
  `--staged` (repo doc-trees or fed files) through a reviewable dry-run
  manifest before anything lands in the store; redaction and collision-safe
  identities included.
- **One graph of decisions, documents and code** — documents, knowledge and
  memories are linked to the entries, files and symbols their text names, and
  the links keep themselves up to date. `cairn impact` and `explore` list what
  is linked to the code under **Knowledge**; `cairn knowledge related <entry>`
  shows one entry's neighbours; an agent can suggest more links with
  `cairn knowledge suggest`, and only you accept them
  (`cairn knowledge review`). See
  [the knowledge graph](docs/cli-reference.md#the-knowledge-graph).
- **Always fresh** — incremental `cairn update` (git-diff-driven), driven
  automatically by the agent and git hooks, and `cairn doctor`'s health
  checks gating CI.
- **100% local** — one SQLite store under `~/.cairn`; no network calls by
  default (an optional embeddings server is the only outbound path), no
  telemetry egress.
- **Agent-first surfaces** — the same store backs 19 MCP tools and the CLI;
  `cairn install-agents` wires every detected client in one command. A VS
  Code extension (hover blast radius, code-lens counts, compass/memory
  panel, zero-config local server) installs from the `cairn-ext.vsix` on
  each [release](https://github.com/tanlnm512/cairn/releases).
- **Local dashboard** — `cairn dashboard` opens a loopback web console at
  `127.0.0.1:8765`: interactive graph with symbol search, recorded
  tool-call history and token usage (MCP + CLI, mode-labeled estimates),
  session chains, health/memory panels, a global workspace selector in the
  topbar (every view follows the selection), a `Ctrl/Cmd+K` command palette
  (views, workspaces, symbol search), repo-scoped wiki navigation (grouped
  catalog with filters and search, breadcrumbs, in-page TOCs, prev/next,
  graph cross-links), knowledge views over the ingested docs (`/knowledge`
  catalog with family/status/tag filters, per-doc detail with supersede
  chain, relationship panel, and linked code refs, and a `/knowledge/graph`
  relationship canvas whose legend chips filter edges in place), a
  collapsible grouped sidebar, a dark/light theme
  whose flip re-colors the live graph canvas in place (no reload; canvas
  physics respects `prefers-reduced-motion`), CSV/JSON export of any
  filtered view, an Embeddings status view (probe
  health, fallback state, per-knob config sources) with the degradation
  banner, and a Settings page that persists embedding-backend configuration
  to `~/.cairn/config.json`.

## How It Works

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="docs/diagrams/readme-architecture-dark.png">
  <img src="docs/diagrams/readme-architecture.png" alt="cairn architecture: AI coding agents reach three surfaces — the MCP server over Streamable HTTP, the CLI and the dashboard — that share one local SQLite store; an LLM task queue runs off-path and writes only through a deterministic critic gate">
</picture>

One static binary, one local SQLite store per workspace — the machinery in
four parts.

- **One binary, three surfaces, one store.** MCP daemon (Streamable HTTP
  `:9876`, 19 tools), CLI, and dashboard (`:8765`) all read the same
  per-workspace SQLite store. Underneath: graph engine = `cairn-store` +
  `cairn-build` + `cairn-parse`; retrieval, knowledge & memory, compass &
  wiki = `cairn-query` (crate map in
  [docs/architecture.md](docs/architecture.md)).
- **Code becomes a labeled graph.** `cairn build`: take the flock build
  lock → scan → parse on a rayon pool (15 languages) → insert → resolve
  through tiers 0-4 → derive, all into a staged store installed by atomic
  rename that carries the vectors of documents, knowledge and memories and
  the telemetry across. Derived indexes are opt-in (`--with-closure`,
  `cairn dataflow build`); incremental `cairn update` is git-diff driven.
- **Queries are deterministic.** Code is ranked by the words of the query;
  documents and memories by words and, where they have vectors, by meaning,
  fused by RRF. Precise mode follows only `exact` edges. One daemon per
  workspace store is shared by every client; one writer at a time through the
  flock build lock; full builds land as an atomic rename; CLI reads repair
  drift before answering, deferring behind a stale-graph banner while a build
  holds the lock.
- **Knowledge is verified, not generated.** The LLM only ever runs
  off-path: its work is a file-based task queue (`.knowledge/_tasks/`,
  `cairn task claim` / `cairn task complete`), and the deterministic critic
  verifies every cited file and symbol against the graph before a result
  is promoted.

![Eight crates, one direction of dependence: cairn-cli on top; cairn-daemon above cairn-query; cairn-build and cairn-query side by side above cairn-embed, cairn-util and cairn-parse; cairn-store as the floor](docs/diagrams/crate-architecture.svg)

Deep dives: [architecture](docs/architecture.md) ·
[architecture diagrams](docs/architecture-diagrams.md) ·
[HTML edition](docs/diagrams/architecture.html) · [indexing](docs/indexing.md)
· [MCP tools](docs/mcp-tools.md) · [deployment](docs/deployment.md).

## Self-demo

CI replays frozen parity goldens against the release binary — MCP fixtures,
canonical `.kg` dumps, and CLI captures over the pinned self corpus (a
captured snapshot of this repository), all under `rust/golden/` and driven by
`cargo xtask` — so engine output cannot silently drift. Try it on
a clone — the build takes seconds:

```bash
git clone https://github.com/tanlnm512/cairn && cd cairn
cairn build
cairn def load_pinned_store         # -> rust/crates/xtask/src/parity.rs
cairn impact load_pinned_store      # -> real transitive callers (non-empty)
sqlite3 "$(cairn config --db)" \
  "SELECT COUNT(*) FROM edges WHERE resolution='exact' AND target_id IS NULL"   # -> 0
```

## CLI Reference

`cairn --help` (or `cairn <group> --help`) is authoritative; every install
channel runs the same binary. The essentials:

| Command | What it does |
|---------|--------------|
| `cairn serve` | Run the MCP daemon in the foreground (Streamable HTTP `:9876`, read-write by default; `--read-only` opts out) |
| `cairn connect` | Ensure the MCP daemon is running (starts it on first dial) and print its URL |
| `cairn dashboard` | Local web console, loopback :8765 (views + Settings) |
| `cairn census` | Preview what would be indexed and suggest excludes for `cairn.json` |
| `cairn index` | Full rebuild shown step by step, ending with route and link counts |
| `cairn build` / `cairn update` | Full build / incremental reindex (`--staging` builds to a temp DB and atomic-swaps) |
| `cairn def <symbol>` | Find a symbol's definition |
| `cairn impact <symbol>` | Within-repo blast radius (precise default; `--fuzzy` to audit), then the documents and decisions linked to the symbol or its file |
| `cairn blast` | Diff-based reverse-dependency radius (`--base <ref>`, text/markdown/mermaid/json, precise default with `--fuzzy` opt-in; empty radius exits 0, unknown base reports fetch-depth guidance) |
| `cairn map` | Deterministic repository orientation: directory clusters, counts, hubs, hotspots, and dropped counts (`--json`; capped with `--max-clusters` / `--max-hubs` / `--max-hotspots`) |
| `cairn grep <pattern>` | Regex or literal search across indexed files, grouped by enclosing symbol (`-i`, `--fixed`, `--in <prefix>`, `--max-hits`; reports dropped hits/groups) |
| `cairn search "QUERY"` | Code, documents and memories in one ranked list (see [below](#cairn-search)) |
| `cairn embed` | Optional: create vectors for documents, knowledge and memories, so they are found by meaning too (code needs none) |
| `cairn pack --task "<text>" --budget <N>` | One-shot token-budgeted context block: ranked sources, blast lines, compass excerpt, memories |
| `cairn review` | Diff-scoped review pack (`--base`), pre-submit memory guard (`--pre-submit [--gate]`), comment capture (`--capture-event`) |
| `cairn context <file>` | Compass + memory + wiki context for a file |
| `cairn story --file <story.md>` | Map a user story to its flow: entry candidates, numbered steps with `file:line`, Mermaid diagram, found / NOT FOUND / unclear per acceptance criterion (MCP: `trace_flow` with `story`); `--recheck [FLOW]` re-verifies confirmed flows and exits 1 on drift |
| `cairn memory / compass / wiki / task / knowledge …` | The layered stores + LLM task queue (memory: `timeline <symbol>`, `review` for captured drafts; recall is `cairn search --scope memory`) |
| `cairn knowledge import <path>` | Import markdown, PDF and DOCX documents (`--dry-run` previews; `--type` stores the markdown files of a folder as knowledge documents); `cairn knowledge import --staged`, without a path, reviews first |
| `cairn knowledge related <entry>` | What a document or memory is linked to: entries and code |
| `cairn knowledge suggest` / `review` | Pairs an agent may link, and your decision on its suggestions |
| `cairn term add\|list\|remove` | Business terms: read a word people say as the word the code uses when checking stories |
| `cairn install-agents` / `cairn uninstall` | Wire / remove agent integration (`--refresh` updates installed files after an upgrade) |
| `cairn doctor` | Health checks (PASS/WARN/FAIL; exit code gates CI) |
| `cairn report` | Redacted diagnostic bundle for bug reports (never uploads) |

### `cairn search`

`cairn search "QUERY"` ranks code, documents and memories in one list; every
hit names its layer (`code`, `docs`, `memory`) and an id with a layer prefix
(`sym:`, `doc:`, `wiki:`, `know:`, `mem:`). No hit exits 1, a bad option
exits 2.

Code is matched word by word in symbol names, qualified names, file paths and
doc comments; a name is also split at `_` and where its case changes, so
"parse http request" finds `parseHTTPRequest`. With `--scope code` an exact
name comes first, no embedding server is contacted and `backend` in `--json`
is null.

| Option | Default | Meaning |
|--------|---------|---------|
| `--mode hybrid\|semantic\|keyword` | `hybrid` | `hybrid`: code by words, documents and memories by words and meaning; `semantic`: documents and memories by meaning (an error with `--scope code`; over every layer, code is not searched and a note says so); `keyword`: words only (`*` wildcards on code names) |
| `--scope code\|docs\|memory\|all` | `all` | symbols; document passages, knowledge documents, wiki and compass pages; memories; or every layer |
| `--all-stores` | off | code of every registered workspace store, each hit naming its workspace (`--scope code` only) |
| `--limit N` | 20 | most hits, 1–1000 |
| `--threshold F` | 0.3 | similarity a docs vector hit must reach, 0.0–1.0; no effect on code |
| `--no-cache` | off | search afresh even when an accepted path matches |
| `--include-callers` | off | each code hit's own callers and callees, at most 5 each (`--scope code` only) |
| `--kind KIND` | none | only code hits of this symbol kind (`--scope code` only) |
| `--tier TIER` | none | only memories of this tier: raw, drafts, tribal, archived, pending (`--scope memory` only) |
| `--as-of DATE` | none | memories as they stood at an ISO-8601 date (`--scope memory` only) |
| `--include-superseded` | off | include superseded memory revisions (`--scope memory` only) |
| `--json` | off | one JSON document on stdout |
| `--db PATH` | resolved store | the store to search |
| `--knowledge PATH` | `CAIRN_KNOWLEDGE`, else `.knowledge` beside `--db`, else the store's | the knowledge bundle for documents and memories |

Deep reference: [docs/cli-reference.md](docs/cli-reference.md).

## MCP Tools

19 tools across five layers — same store as the CLI:

| Layer | Tools |
|-------|-------|
| **search** (1) | `search` — code, documents and memories in one ranked list (parameters below) |
| **graph** (10) | `find_definition`, `get_callers` / `get_callees`, `impact_analysis`, `cross_repo_deps`, `repo_map`, `file_api`, `explore` (the aggregator — recommended first call), `path` (shortest structural path between two symbols), `visualize_graph` |
| **knowledge base + compass** (4) | `get_compass`, `wiki_read` (one imported document page or section, as a `search` docs hit names it), `trace_flow`, `generate_flow` |
| **memory** (1) | tribal memory: `record_memory`; recall is `search` with `scope=memory` (lifecycle and maintenance verbs such as `promote`, `demote`, `forget`, `decay` and `purge` are CLI-only; the full list is in [docs/cli-reference.md](docs/cli-reference.md)) |
| **knowledge docs** (3) | OKF business docs / workflows: `knowledge_add`, `knowledge_status`, `trace_workflow`; document search is `search` with `scope=docs` (delete and wiki generation are CLI-only: `cairn knowledge remove`, `cairn wiki generate`) |

`search` takes the `cairn search` options as parameters, with the same
defaults and limits; a bad value returns an error result naming the
parameter, never a clamped answer:

| Parameter | Default | Meaning |
|-----------|---------|---------|
| `query` | required | symbol name, keywords or a question |
| `mode` | `hybrid` | `hybrid`, `semantic` or `keyword`; code has no semantic search, so `semantic` with `scope=code` is an error result |
| `scope` | `all` | `code`, `docs`, `memory` or `all` |
| `all_stores` | `false` | code of every registered store (`scope=code` only) |
| `limit` | 20 | most hits, 1–1000 |
| `threshold` | 0.3 | similarity a docs vector hit must reach, 0.0–1.0; no effect on code |
| `cache` | `true` | `false` is `--no-cache`: search afresh |
| `include_callers` | `false` | each code hit's callers and callees (`scope=code` only) |
| `kind` | none | only code hits of this symbol kind (`scope=code` only) |
| `tier` | none | only memories of this tier (`scope=memory` only) |
| `as_of` | none | memories as of an ISO-8601 date (`scope=memory` only) |
| `include_superseded` | `false` | include superseded memory revisions (`scope=memory` only) |

Per-tool shapes and examples: [docs/mcp-tools.md](docs/mcp-tools.md).
Resolver edge cases (empty precise results, Kotlin `operator fun invoke`
idioms, vendored-code noise in fuzzy lists) are cataloged in the tool-behaviors reference shipped with the agent skill (`rust/crates/cairn-cli/templates/agent_integration/skill/references/tool-behaviors.md`).

## Configuration

Workspace `cairn.json` may set `"include_nested_repos": true` to index
initialized submodules and nested child repositories under prefixed repo ids;
the default is `false`. `"exclude"` globs drop paths from indexing. This
repository's own `cairn.json` keeps two directories out of its index: the
vendored dashboard chunks under
`rust/crates/cairn-cli/dashboard-assets/static/chunks/` (minified
third-party code) and the frozen golden corpora under `rust/golden/`.

The engine is dependency-light and network-free: every command runs from the
binary alone on every install channel. `cairn knowledge import`
converts `docx` and PDF natively (PDF yields paragraph text; `cairn.json`'s
`ingest` key holds the classification rules).

Where state lives: a store-key directory under `~/.cairn` (`CAIRN_HOME`)
holds each workspace's `.kg` SQLite store and `.knowledge/` OKF bundle;
`--workspace`, `CAIRN_WORKSPACE`, or the nearest registered ancestor of the
cwd choose the store.

The environment knobs the engine reads. The embedding knobs choose and
configure the embedder of documents, knowledge and memories; code is never
embedded. They are read from the environment first, then
`~/.cairn/config.json` (written by the dashboard Settings page);
`cairn doctor`'s `config` check prints the value in effect, and where it came
from, for the embedding, worker, telemetry and read-only knobs.
[docs/architecture-diagrams.md](docs/architecture-diagrams.md) lists the same
knobs with their defaults.

| Variable | Effect |
|----------|--------|
| `CAIRN_HOME` | store location (default `~/.cairn`) |
| `CAIRN_WORKSPACE` | workspace whose store a command uses (default: the nearest registered ancestor of the cwd, else the cwd) |
| `CAIRN_DB` / `CAIRN_KNOWLEDGE` | override the store files inside that workspace (`.kg` and `.knowledge/`); `--db` wins over `CAIRN_DB`. The knowledge folder of a command is `--knowledge`, else `CAIRN_KNOWLEDGE`, else the `.knowledge` beside `--db`, else the store's |
| `CAIRN_EMBED_BACKEND` | `local` (default; resolves to the dep-free hash embedder), `native` (in-process bge-m3, `local-embed` feature builds only; falls back to hash until `cairn embed --download-model` warms the model cache), or an OpenAI-compatible embeddings server: `omlx`, `ollama`, or `server` + `CAIRN_EMBED_BASE_URL` (`CAIRN_EMBED_SERVER_MODEL`, `CAIRN_EMBED_API_KEY` optional) |
| `CAIRN_EMBED_BASE_URL` | base URL of the embeddings server: required for `CAIRN_EMBED_BACKEND=server`, and it overrides the preset URLs of the `omlx` and `ollama` backends |
| `CAIRN_EMBED_SERVER_MODEL` | model name sent to the embeddings server (default `bge-m3`) |
| `CAIRN_EMBED_API_KEY` | bearer key for the embeddings server (unset by default) |
| `CAIRN_EMBED_TIMEOUT` | embeddings server request timeout in seconds (default 30) |
| `CAIRN_EMBED_SERVER_BATCH` | texts per embeddings server request (default 32) |
| `CAIRN_EMBED_ALLOW_REMOTE_HTTP=1` | allow a cleartext `http` server URL on a non-loopback host (refused otherwise); the dashboard Settings base-URL save applies the same rule |
| `CAIRN_MAX_RESULT_CHARS` | cap for MCP tool text results (default 60000; read in `cairn-daemon/src/server.rs`) |
| `CAIRN_MCP_API_KEY` | bearer key for the MCP daemon: resolved from `--api-key`, then this variable, then `CAIRN_HOME/mcp-api-key`; required on non-loopback binds |
| `CAIRN_WORKERS` | parse-pool size (default: CPU count) |
| `CAIRN_READ_ONLY` | open the store read-only, skipping the pre-query freshness refresh (what `cairn serve --read-only` sets for the daemon); affirmative values are `1`/`true`/`yes`/`on` case-insensitively |
| `CAIRN_NO_REFRESH=1` | skip the freshness refresh before a CLI read; the read answers from the stale graph behind its banner |
| `CAIRN_REPO_NAMESPACES` | JSON object of `namespace: repo` pairs that overrides the cross-repo namespace map (default: `cairn.json`, then a built-in table); read wherever the map is resolved: the CLI, the MCP `impact_analysis` and `cross_repo_deps` tools, the dataflow build and the knowledge tools |
| `CAIRN_SCIP_COMMANDS` | any non-empty value lets `index`, `build` and `init` start a SCIP indexer that `cairn.json` asks for: a known one such as `scip-typescript`, or the repo-committed `scip.commands` argv; otherwise existing index files are used and none is started, because an indexer can run code of the repository |
| `CAIRN_DATAFLOW_MAX_SYMBOLS` | cap on the precomputed per-symbol impact index written by `cairn dataflow build` (default 2000) |
| `CAIRN_LLM_BACKEND` | `droid`, `opencode` or `claude`: `cairn memory capture` and `cairn compass generate --use-llm` drive that agent CLI; any other value queues a task instead |
| `CAIRN_EMBED_MODEL_STAMP` | overrides the model stamp of new and searched vectors from an embeddings server (default `server/<host>/<model>`) |
| `HF_HOME` / `FASTEMBED_CACHE_DIR` | cache root for the native bge-m3 model weights (`local-embed` builds); `HF_HOME` wins over `FASTEMBED_CACHE_DIR`, else `<CAIRN_HOME>/fastembed-cache` |
| `CAIRN_TELEMETRY=off` | master kill switch for the local telemetry tables (daemon and CLI writers) |
| `CAIRN_TOOL_METRICS_MAX_ROWS` | tool-metrics retention cap (default 50000; oldest rows pruned) |
| `CAIRN_TOOL_METRICS_MAX_AGE_SECONDS` | tool-metrics retention window in seconds (off when unset) |
| `CAIRN_BIN` | engine binary a daemon start execs (default: the running `cairn`, then `PATH`) |
| `CAIRN_HOOK_CHILD` | marks a cairn process spawned inside a hook (`cairn hooks run` sets it to `1` on its children, as does `memory capture` on the backend it launches); when it is `1` or `true` `cairn hooks run` exits 0 without work — export it as `1` around spawners of agent CLIs to keep hooks from recursing |

`CAIRN_RERANK`, `CAIRN_RERANK_MIN_MARGIN`, `CAIRN_FUSION`,
`CAIRN_ANN_BACKEND`, `CAIRN_CHUNK_VARIANT` and a `rerank_enabled` file in
`CAIRN_HOME` have no effect; they are ignored without an error.

## Supported Platforms & Agents

- **Platforms** — macOS aarch64 / x86_64, Linux aarch64 / x86_64 (static
  musl + manylinux wheels) and Windows x86_64, shipped via PyPI (`cairn-intel`)
  and GitHub Release tarballs; `make ci-local` replicates CI in a clean Linux
  container.
- **Agents** — Claude Code, Cursor, ZCode, Droid, opencode, agy, kilo, omp —
  wired by `cairn install-agents`, or any MCP client via the
  manual JSON block above.

## Documentation

| Read | For |
|---|---|
| [docs/architecture.md](docs/architecture.md) | system shape, storage layout, crate map |
| [docs/architecture-diagrams.md](docs/architecture-diagrams.md) · [HTML edition](docs/diagrams/architecture.html) | the same architecture as diagrams, at seven zoom levels — Mermaid sources in the first; the second is the architecture text with every figure rendered (open it from a checkout) |
| [docs/indexing.md](docs/indexing.md) | how `cairn build` / `update` work, resolver tiers |
| [docs/modules/](docs/modules/index.md) | module map: one owning module per engine file, the import rules the drift gate enforces, the debt baseline |
| [docs/mcp-tools.md](docs/mcp-tools.md) · [docs/cli-reference.md](docs/cli-reference.md) | the two tool surfaces |
| [docs/deployment.md](docs/deployment.md) | HTTP serving: key policy, networked and container deployment |
| [docs/release-checklist.md](docs/release-checklist.md) | release procedure |
| [docs/flows/](docs/flows/index.md) | business-flow reference: stable F1–F9 IDs, overview chart, per-flow test coverage |

## Troubleshooting

- `cairn: command not found` after installing → add `~/.local/bin` to your
  `PATH` (`export PATH="$HOME/.local/bin:$PATH"`), or run
  `uv tool update-shell` / `pipx ensurepath`.
- `cairn doctor` — health checks with PASS/WARN/FAIL each; non-zero exit
  means an active degradation (agents can gate on it).
- `cairn report` — redacted diagnostic bundle for bug reports; it never
  uploads anything.
- Empty `impact` / `get_callers` on a symbol you know is used → it's precise
  mode: retry `--fuzzy` / `fuzzy=true`; the name-matches list is labelled.
- `This index has no routes or inferred links` → the index was written by an
  older cairn; run `cairn index` once.
- `cairn update` did nothing on a fresh clone → that's correct (clean tree,
  no diff); run `cairn build` first.
- Document or memory hits look like token matches → the hash backend is
  active; point `CAIRN_EMBED_BACKEND` at an embeddings server (see
  [Configuration](#configuration)) and re-run `cairn embed`.

## Development

The engine is the Rust workspace under `rust/`:

```bash
cargo fmt --manifest-path Cargo.toml --all
cargo clippy --manifest-path Cargo.toml --workspace -- -D warnings
cargo test --manifest-path Cargo.toml --workspace
```

Repo dev gates and the frozen-oracle replays are the `xtask` crate:

```bash
cargo xtask                       # list the dev gates and oracle replays
cargo xtask parity --store self   # oracle replay against the release binary
make ci-local                     # clean-room CI replication in a Linux container
cargo xtask agent-eval --compare  # local only: scores a real Claude Code run, spends tokens
```

Releases are cut by tagging `vX.Y.Z`: the tag-triggered workflows publish the
PyPI wheels and attach the platform binaries to the GitHub Release (see
[docs/release-checklist.md](docs/release-checklist.md)).
Contributions follow [CONTRIBUTING.md](CONTRIBUTING.md).

## Dependency Licenses

MIT-licensed. The binary links only permissive crates (MIT, Apache-2.0,
BSD, ISC, Zlib, Unicode-3.0, CC0-1.0); `Cargo.lock` is the
authoritative inventory and cargo-deny gates it against that allow-list on
every change — see [NOTICE](NOTICE). An embeddings server configured
through `CAIRN_EMBED_BACKEND` stays outside cairn's dependency tree entirely.

## Status

**Beta — pre-1.0.** Public surfaces (CLI flags, MCP tool shapes,
knowledge-file layout) may still shift before 1.0. Feedback welcome via
[GitHub issues](https://github.com/tanlnm512/cairn/issues).

## License

[MIT](LICENSE) — © 2025–2026 Tan Le
