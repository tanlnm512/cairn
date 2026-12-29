# Architecture diagrams

← [README](../README.md) · [Architecture](architecture.md)

Read this when a picture explains the system better than prose: the material of
[architecture.md](architecture.md), drawn at seven zoom levels. Every diagram
lists the files it was drawn from; symbols and paths are cited, never line numbers.

Reading order = zoom level: **orientation → data in → data model → data out →
surfaces → knowledge → operations**.

Every figure is rendered as a standalone SVG under `docs/diagrams/`, and
some are embedded beside the reference pages that describe them. All of them,
with the text of [architecture.md](architecture.md), make up the HTML
edition, [diagrams/architecture.html](diagrams/architecture.html).

---

## 1. Orientation

### 1.1 System context — who talks to cairn, and what cairn talks to

```mermaid
flowchart LR
    subgraph actors["Who uses it"]
        AG["AI coding agents<br/>Claude · Cursor · ZCode · Droid · Gemini · OpenCode …"]
        DEV["Developer"]
        EXT["VS Code extension"]
    end

    subgraph cairn["cairn — one static binary"]
        MCP["MCP daemon<br/>Streamable HTTP :9876 · 19 tools"]
        CLI["CLI<br/>cairn &lt;command&gt;"]
        DASH["Dashboard<br/>127.0.0.1:8765 · read-only"]
    end

    subgraph state["Local state — nothing leaves the machine"]
        KG[(".kg<br/>graph · FTS5 · doc and memory vectors · telemetry")]
        OKF[(".knowledge/<br/>docs · compass · wiki · memory")]
        HOME[("~/.cairn<br/>workspaces.json · config.json")]
    end

    subgraph ext["Outside the binary"]
        SRC[("Source workspace<br/>repos on disk")]
        EMB["Embeddings server<br/>OpenAI-compatible (optional)"]
        SCIP["SCIP indexers<br/>on PATH (optional)"]
        AGENT["Agent working the task queue<br/>(LLM or human)"]
    end

    AG -- "tools/call" --> MCP
    DEV --> CLI
    DEV --> DASH
    EXT -- "spawns or adopts the dashboard<br/>/editor/* JSON" --> DASH
    CLI -- "serve · connect" --> MCP

    MCP --> KG
    MCP --> OKF
    MCP -- "source spans" --> SRC
    MCP -- "query embedding (docs, memory)" --> EMB
    CLI --> KG
    CLI --> OKF
    CLI --> HOME
    CLI -- "scan · parse · git diff" --> SRC
    CLI -- "embed docs · knowledge · memories" --> EMB
    CLI -- "generate index" --> SCIP
    DASH --> KG
    DASH --> OKF
    DASH -- "Settings (its only write)" --> HOME
    OKF -. "task claim / complete" .- AGENT
```

The design rule this picture encodes: cairn never calls an LLM in-process. LLM-quality text (wiki pages, compass polish, skills) is produced by an outside agent through the task queue, and a deterministic critic checks every result against the graph.

Source: `docs/architecture.md`, `docs/mcp-tools.md`, `rust/crates/cairn-cli/src/{cmds_connect,cmds_serve,cmds_dashboard}.rs`, `rust/crates/cairn-build/src/{embeddings,scip/indexers}.rs`.

### 1.2 Crate architecture — who depends on whom

```mermaid
flowchart TB
    CLI["cairn-cli — bin + lib<br/>clap command tree · dashboard · agent install · hooks"]
    DAEMON["cairn-daemon — lib<br/>Streamable-HTTP MCP server · auth · /healthz · lifecycle"]
    BUILD["cairn-build — lib<br/>scanner · builder · resolver · incremental · closure · knowledge and memory embedding · SCIP"]
    QUERY["cairn-query — lib<br/>search · navigation · graph traversal · knowledge · memory · wiki · tasks"]
    PARSE["cairn-parse — lib<br/>15 tree-sitter grammars → ParsedFile"]
    EMBED["cairn-embed — lib<br/>embedding backends: hash · server · in-process model"]
    UTIL["cairn-util — lib<br/>JSON rendering helpers"]
    STORE["cairn-store — lib<br/>.kg schema · connections · staged swap · canonical dump"]
    XTASK["xtask — bin, dev only<br/>repo gates · replay oracles · bump"]
    VEND[("vendored<br/>tree-sitter-dart · sqlite-vec")]

    CLI --> DAEMON
    CLI --> BUILD
    CLI --> QUERY
    CLI --> PARSE
    CLI --> STORE
    DAEMON --> QUERY
    DAEMON --> STORE
    BUILD --> PARSE
    BUILD --> EMBED
    BUILD --> UTIL
    BUILD --> STORE
    QUERY --> EMBED
    QUERY --> UTIL
    QUERY --> STORE
    EMBED --> STORE
    XTASK --> BUILD
    XTASK --> QUERY
    XTASK --> STORE
    PARSE --> VEND
    STORE --> VEND
```

Arrows read "depends on". Three things to notice:

- **`cairn-store` is the floor** and depends on no workspace crate; everything above it opens the store through it.
- **`cairn-build` and `cairn-query` sit side by side**: neither depends on the other. Both embed through `cairn-embed`, so embedding and the query path agree on the backend and model stamp. What the build needs from the query side (concept text for the knowledge and memory passes, the caller traversal for the dataflow index) reaches it as a trait `cairn-cli` implements (`ConceptSource`, `ImpactSource`).
- **The daemon is a library with no binary of its own**: `cairn-cli` links it and `cairn serve` / `cairn connect` are what actually start it. The CLI and the MCP server therefore share one query core; every MCP tool is a thin dispatch arm over a `cairn-query` function.

Source: `Cargo.toml`, `rust/crates/*/Cargo.toml` (path dependencies), `rust/crates/cairn-build/src/{embeddings,dataflow}.rs`, `rust/crates/cairn-cli/src/concept_source.rs`.

### 1.3 Repository map

```
Cargo.toml                     workspace manifest at the repo root; crates live under rust/
rust/crates/
  cairn-store/                 schema.rs · conn.rs · swap.rs · dump.rs · paths.rs
  cairn-util/                  json_compat.rs
  cairn-embed/                 lib.rs · http.rs · embed_native.rs
  cairn-parse/                 registry.rs · model.rs · parser_{script,jvm,apple,web,sys}.rs · generic.rs
  cairn-query/                 tools_{nav,search,flow,repo,federation,km,wiki}.rs · word_search.rs · graph.rs · blast.rs
                               tasks.rs · ingest.rs · review.rs · skillgen.rs · entry_links.rs
                               (graph, tasks, ingest, tools_km and entry_links keep their code in <name>/)
  cairn-build/                 scanner.rs · builder.rs · resolver.rs · incremental.rs · closure.rs
                               embeddings.rs · embed_pass.rs · dataflow.rs · scip/
  cairn-daemon/                server.rs · tools.rs · lifecycle.rs · auth.rs · conn_pool.rs · healthz.rs
  cairn-cli/                   cli.rs · help.rs · cmds_{core,knowledge,system,lifecycle,doctor,serve,connect,agents,dashboard}.rs
                               dashboard/ · agent_install.rs · agent_hooks.rs · pack.rs · link_update.rs
                               (cmds_core, cmds_knowledge, cmds_lifecycle, cmds_doctor and agent_install keep their code in <name>/)
  xtask/                       repo gates, replay oracles, version bump
rust/vendor/                   tree-sitter-dart · sqlite-vec (patched)
rust/golden/                   frozen MCP/CLI goldens · pinned stores · canonical dumps
docs/                          architecture · indexing · mcp-tools · cli-reference · deployment · flows/
tests/fixtures/                golden parser samples · scip-indexing fixtures
extensions/vscode/             VS Code extension (own release workflow)
.github/workflows/             ci · rust · rust-parity · review · release · release-rust
                               extension-release · release-dryrun · weekly-smoke
```

Roughly 108 000 lines of Rust; `cairn-cli` (35 k), `cairn-query` (31 k) and `cairn-build` (16 k) carry most of it.

### 1.4 Business flows at a glance

| ID | Flow | Entry surface | Core modules | Store |
|---|---|---|---|---|
| F1 | Graph indexing / build | CLI `index` `census` `build` `update` `import-scip` `sync` | `cairn-build` (scanner, builder, resolver, incremental, closure, scip), `cairn-parse` | `.kg` core tables, staged swap |
| F2 | Graph query & navigation | MCP nav/flow tools + ~19 CLI commands | `cairn-query` (`tools_nav`, `tools_flow`, `graph`, `blast`, `review`) | `symbols`, `edges`, `transitive_edges`, `dataflow` |
| F3 | Search & embeddings | MCP `search` + CLI `search` `embed` | `search` (one ranking path over every layer), `word_search`, `tools_documents`, `cairn-build::embed_pass` | `symbols` (code, by words); `document_embeddings`, `knowledge_embeddings`, `memory_embeddings` |
| F4 | Knowledge & compass | MCP `knowledge_*` `get_compass` + CLI `knowledge` `compass` | `tools_km`, `entry_links`, `ingest`, `skillgen` | `.knowledge/` + `knowledge_*` tables |
| F5 | Wiki via LLM task queue | CLI `wiki` `task` | `tools_wiki`, `tasks` | `.knowledge/_tasks/`, `.knowledge/wiki/` |
| F6 | Memory lifecycle | MCP `record_memory` + `search` scope memory + CLI `memory *` | `tools_km` (memory), `agent_hooks` | `.knowledge/memory/{raw,drafts,tribal,archived}` |
| F7 | Federation & cross-repo | MCP `search` `all_stores` `cross_repo_deps` + CLI `search --all-stores` `deps` | `search::stores`, `tools_federation`, `graph::cross_repo` | `workspaces.json` + each store read-only |
| F8 | MCP daemon serving | CLI `serve` `connect` + HTTP `/mcp` `/healthz` | `cairn-daemon` | `.kg` pooled, daemon home |
| F9 | Read-only dashboard | CLI `dashboard` + HTTP routes | `cairn-cli::dashboard` | `.kg` / `.knowledge/` read-only |

Source: `docs/flows/index.md`, `docs/flows/business-flows.md`.

---

## 2. Data in — how code becomes a graph (flow F1)

### 2.1 Parser architecture

```mermaid
flowchart LR
    FILE["source file<br/>path · language · text"]
    DISP["parse_dispatch.rs<br/>catch_unwind → a parse_errors row, never an abort"]

    P1["parser_script.rs"]
    P2["parser_jvm.rs"]
    P3["parser_apple.rs"]
    P4["parser_web.rs"]
    P5["parser_sys.rs"]
    P6["parser_sys.rs RustTier<br/>→ generic.rs (generic tier)"]

    G1["python · php · ruby · dart"]
    G2["kotlin · java"]
    G3["swift · objc"]
    G4["typescript · tsx · javascript"]
    G5["go · c · cpp · csharp"]
    G6["rust"]

    RAT["rationale.rs<br/>NOTE / WHY / HACK marker comments"]
    OUT["ParsedFile — model.rs<br/>symbols · edges · imports · rationale<br/>+ sha256 hash · line_count"]

    FILE --> DISP
    DISP --> P1 & P2 & P3 & P4 & P5 & P6
    P1 --- G1
    P2 --- G2
    P3 --- G3
    P4 --- G4
    P5 --- G5
    P6 --- G6
    P1 & P2 & P3 & P4 & P5 & P6 --> RAT
    P1 & P2 & P3 & P4 & P5 & P6 --> OUT
```

Every parser walks a tree-sitter concrete syntax tree; the grammars are crates compiled into the binary (`registry.rs` routes them; Dart is vendored, Kotlin is pinned to an upstream commit). There is no runtime grammar loading and no hand-written lexer.

| Module | Languages | Worth knowing |
|---|---|---|
| `parser_script.rs` | python, php, ruby, dart | Python decorators → `decorates`; Ruby `require*` / `load` become imports; Dart resolves relative imports |
| `parser_jvm.rs` | kotlin, java | Kotlin field-type prescan feeds receiver-type inference; `extends` / `implements` |
| `parser_apple.rs` | swift, objc | Swift class / actor / struct / protocol; ObjC categories named `Class+Cat` |
| `parser_web.rs` | typescript (`.ts .tsx .mts .cts`), javascript (`.js .jsx .mjs .cjs`) | relative-import resolution by index + extension probing; capitalized JSX tags → `references`; declared receiver types and NestJS route decorators |
| `parser_sys.rs` | go, c, cpp, csharp | Go anonymous struct fields and interface elements → `embeds` |
| `parser_sys.rs` RustTier → `generic.rs` | rust | the only generic-tier language: definitions and spans, calls resolved only by a typed receiver (`self`, `Self::`, `Type::`), to a free function of the same file, or along a `use` / module path to the file that defines it; `use` leaves become imports, no hierarchy edges |

Parsers emit `calls` (every language), `extends` / `implements`, `with` (dart), `embeds` (go), `decorates` (python) and `references`. Every reference leaves the parser **name-based**; pinning it to a target is the resolver's job (2.3).

Source: `rust/crates/cairn-parse/src/*`, `rust/crates/cairn-build/src/parse_dispatch.rs`, `docs/indexing.md`.

### 2.2 Full build pipeline — `cairn index`, `cairn build`

```mermaid
flowchart TD
    A["cairn index · cairn build · cairn init"] --> B["Take the build lock<br/>flock on the .kg.build.lock file · non-blocking"]
    B --> C{"Full build discovers zero repos<br/>while the store already holds a graph?"}
    C -- yes --> X["Refuse — keep serving the old store"]
    C -- no --> D["Scan — scanner.rs<br/>discover repos by .git dirs · 4-layer file filter · sha256 each file"]
    A -- "--repo X" --> R["Rebuild that one repo in place<br/>repo_build_state = building, cleared when done"]
    D --> E["Write everything into a staging store  .kg.tmp"]
    E --> F["Pass 1 · register<br/>upsert repos · record skipped_files"]
    F --> G["Pass 2 · parse<br/>rayon pool sized by CAIRN_WORKERS · results re-sorted to scan order"]
    G --> H["Pass 3 · insert (one transaction)<br/>files · symbols · imports · contains + reference edges · rationale<br/>type_facts · routes"]
    H --> I["Pass 4 · resolve<br/>resolver.rs per repo → exact · ambiguous · unresolved<br/>then calls with a declared type"]
    I --> J["Pass 5 · derive (one transaction)<br/>imports edges → SCIP overlay (best-effort) → inferred_links (at most 200,000)"]
    J --> K["--staging only: before-swap hook<br/>closure with --with-closure · checkpoint · refuse an empty build"]
    K --> L["install_staged — swap.rs<br/>carry telemetry + document, knowledge and memory vectors<br/>checkpoint the old store · atomic rename  .kg.tmp → .kg"]
    L --> M["Record a build_runs row"]
```

The 4-layer file filter, first match wins: default skip-dirs → nested gitignore → `cairn.json` `exclude` globs → the 1 MB size cap. `include` overrides the first three, never the cap. Every skip is audited into `skipped_files` with a reason. `cairn census` runs only the scan and prints what a build would cover.

Source: `rust/crates/cairn-build/src/{builder,scanner,census,gitignore,config,resolver,links}.rs`, `rust/crates/cairn-store/src/swap.rs`, `rust/crates/cairn-cli/src/cmds_core/build_update.rs` (`build`).

### 2.3 Resolver tiers — how a reference gets its target

```mermaid
flowchart TD
    E["Reference edge from a parser<br/>target_name · ref_name · receiver_type · call_arity"] --> G{"Generic tier?<br/>(rust)"}
    G -- yes --> GT{"typed receiver (self · Self:: · Type::),<br/>a free function of the same file,<br/>or a use / module path to its file?"}
    GT -- "one member / one function" --> X
    GT -- "anything else" --> U0["unresolved<br/>stays name-based"]
    G -- no --> T0{"Tier 0 · receiver dispatch<br/>members of receiver_type,<br/>walking extends / implements ancestors"}
    T0 -- "one survivor" --> X["exact — target_id set, target_name cleared"]
    T0 -- "none or several" --> T1{"Tier 1 · same file"}
    T1 -- "1 candidate, or several with a unique arity" --> X
    T1 -- "0 candidates" --> T2{"Tier 2 · import-aware"}
    T1 -- "several, same arity" --> A["ambiguous — target_id NULL,<br/>target_name kept for fuzzy queries"]
    T2 -- "1 candidate, or arity-unique" --> X
    T2 -- "0 candidates" --> T3{"Tier 3 · same repo"}
    T2 -- "several, same arity" --> A
    T3 -- "1 candidate, or arity-unique" --> X
    T3 -- "0 candidates" --> T4{"Tier 4 · global"}
    T3 -- "several, same arity" --> A
    T4 -- "1 candidate, or arity-unique" --> X
    T4 -- "several" --> A
    T4 -- "0 candidates" --> U["unresolved<br/>stdlib / external"]
```

The first tier that produces candidates decides; later tiers are never consulted for that edge. A candidate declared directly inside a function or method counts only for references in its own file. An `exact` row records the deciding tier in `resolution_basis` (`receiver`, `same_file`, `import`, `same_repo`, `global`); the last two rest on name uniqueness alone. The resolver also stores its three signals on the row (`ref_name`, `receiver_type`, `call_arity`) so an incremental rebuild can re-resolve with identical inputs. Before tier 0 an alias rewrite maps a local import alias back to the imported path's last segment.

A TypeScript or JavaScript call whose receiver has a known declared type never enters these tiers. A concrete class gives one `exact` edge with basis `receiver`; an interface or abstract class leaves the edge `unresolved` and adds rows to `inferred_links`, one per method that may run; any other type leaves it `unresolved`. Rules and limits: [indexing.md](indexing.md#declared-types-routes-and-inferred-links).

Source: `rust/crates/cairn-build/src/resolver.rs`, `docs/indexing.md`.

### 2.4 Precise versus fuzzy — what a query is allowed to follow

```mermaid
flowchart LR
    Q["get_callers · get_callees · impact_analysis"] --> P["Precise (default)<br/>follows only edges with resolution = exact"]
    P -- "has rows" --> OUT["result set — ground truth for blast radius"]
    P -- "calls through an interface<br/>or abstract class" --> INF["Inferred section<br/>get_callers · impact_analysis<br/>may run, not proof"]
    P -- "no precise and no inferred rows" --> F["fuzzy = true<br/>adds name-matched edges<br/>resolution = unresolved or ambiguous"]
    F --> CAND["candidate list — a lead, not truth<br/>verify each hit against the code"]
```

Empty precise does not mean unused: it means no *resolvable* caller. That distinction is the core contract of the query layer. Links from `inferred_links` are never part of either result: `callers`, `impact`, `explore` and `story` show them apart and marked as inferred.

Source: `docs/indexing.md`, `docs/flows/business-flows.md` (F2), `rust/crates/cairn-query/src/tools_nav.rs`.

### 2.5 Incremental update and freshness — keeping the graph honest

```mermaid
flowchart TD
    T1["cairn update<br/>run by the git post-commit / post-checkout hooks<br/>and the agent post_edit hook"]
    T2["cairn update --file P<br/>cairn sync (mtime drift)"]
    T3["Every CLI read: freshness probe<br/>the .kg.probe stamp skips the walk for 2 s<br/>a probe blocked by the build lock never stamps"]
    T1 & T2 & T3 --> L["Open the store under the build lock<br/>swap::open_locked"]
    L --> D["Detect changed files — incremental.rs"]
    D --> D1["git diff --name-only HEAD<br/>+ git ls-files --others --exclude-standard<br/>(or --diff-ref A..B)"]
    D --> D2["stat drift: size or mtime (0.5 s tolerance),<br/>then confirm with a content hash<br/>(hash unchanged → only refresh the stored stat)"]
    D1 & D2 --> G["Graft each changed file in one transaction"]
    G --> G1["snapshot the old symbol names, then delete<br/>edges · imports · rationale · any code vectors · symbols · files row"]
    G1 --> G2["re-parse and re-insert if the file still exists<br/>a parse failure becomes a parse_errors row, never an abort"]
    G2 --> R["After all files<br/>re-run the resolver per repo<br/>repair incoming edges in other files that pointed at removed symbols<br/>re-materialize cross-repo imports edges<br/>recompute calls with a declared type and inferred_links"]
    R --> S["closure_state.stale = 1"]
    S --> M["cairn update only: memory decay pass<br/>skip with --no-decay"]
```

Freshness is **pull-style**: nothing watches the filesystem. Reads repair drift before answering; a repair deferred because a build holds the lock leaves the read on a staleness banner, and the next read retries. A run that was stopped leaves the unfinished files in `closure_state`; the next run that covers the same repositories finishes them. None of these paths creates a vector or contacts an embedding server.

Source: `rust/crates/cairn-build/src/incremental.rs`, `docs/indexing.md`, `docs/architecture.md`.

### 2.6 SCIP overlay — compiler-grade edges on top of tree-sitter

```mermaid
flowchart LR
    CFG["cairn.json<br/>scip.indexes · scip.generated · scip.commands"] --> PICK{"Where does the index file live?"}
    PICK -- "scip.indexes" --> C["Committed index file in the workspace<br/>(no stale guard)"]
    PICK -- "scip.generated" --> G["Index file in the store's scip/ dir<br/>(old when any source file is newer)"]
    C & G --> HAVE{"File there and not old?"}
    HAVE -- yes --> IMP
    HAVE -- no --> OPT{"CAIRN_SCIP_COMMANDS set?"}
    OPT -- "no, old file" --> IMP
    OPT -- "no, missing file" --> NONE["No indexer starts<br/>tree-sitter edges stay · skipped_files row"]
    OPT -- yes --> GEN["Run scip.commands of the language, else KNOWN_INDEXERS<br/>scip-go · scip-java (java, kotlin) · scip-python<br/>scip-typescript · scip-swift · rust-analyzer"]
    GEN --> IMP["import_scip_file_opts — importer.rs<br/>decode the protobuf · join documents to files rows by position"]
    IMP --> STALE{"Source file newer than the index?"}
    STALE -- yes --> KEEP["Keep the tree-sitter edges for that file"]
    STALE -- no --> DEL["Per covered file, inside a SAVEPOINT<br/>delete its calls / references edges"]
    DEL --> INS["Insert edges with source = scip<br/>(a low join yield → skipped_files, keep tree-sitter)"]
    KEEP & INS --> OUT["Edges-only overlay<br/>symbols stay tree-sitter's"]
```

An indexer can run code of the repository, so `cairn index`, `build` and `init` start one only while `CAIRN_SCIP_COMMANDS` is set. `sync` and `update` use existing index files and never start one.

Any failure along the way (missing index, generation error, corrupt protobuf, join anomaly) is recorded as a `skipped_files` reason and the build keeps the tree-sitter edges — SCIP can improve a graph, never break one. Occurrence attribution falls back to the file's `module` symbol when no declared symbol contains the position, and reference occurrences on callable-kind symbols become `calls` edges; the rest are `references`.

Source: `rust/crates/cairn-build/src/scip/{mod,overlay,importer,indexers}.rs`, `rust/crates/cairn-build/src/config.rs`.

### 2.7 Derived indexes — closure, dataflow

```mermaid
flowchart LR
    E[("edges · symbols")] --> C["closure.rs<br/>level-BFS over call · calls · extends · implements<br/>to depth 4"]
    C --> TE[("transitive_edges<br/>PK source_id · target_id · distance")]
    E --> DF["dataflow.rs<br/>per-public-symbol impact<br/>capped at 2000 symbols"]
    DF --> DT[("dataflow<br/>within_repo · cross_repo")]
    TE -- "O(1) multi-hop fast path<br/>(fresh marker + recorded depth)" --> IMP["impact_analysis"]
    KF[(".knowledge/ entry files<br/>+ files · symbols tables")] --> EL["entry_links<br/>names → indexed code"]
    EL --> CL[("knowledge_code_links<br/>entry → symbol · file · folder")]
    CL -- "Knowledge part" --> IMP
    DT -- "CLI collision-guard fallback" --> IMP
```

Neither is produced by a plain build. The closure lands only through the `--staging` before-swap hook (with `--with-closure`) or `cairn closure`; dataflow via `cairn dataflow build`. Both keep their staleness in `closure_state`, and their readers refuse the fast path while the marker reads stale.

The links from knowledge entries to code are a third derived index, and it needs no extra command: `index`, `build`, `update` and `sync` recompute `knowledge_code_links` when the entry files or the code index changed, and the `entry_links` row in `schema_meta` tells whether they did. `impact_analysis` and `explore` read it for their Knowledge part.

Source: `rust/crates/cairn-build/src/{closure,dataflow}.rs`, `rust/crates/cairn-query/src/entry_links/update.rs`, `docs/indexing.md`.

---

## 3. Data model — what is in the store

### 3.1 Entity relationship — core graph and search

```mermaid
erDiagram
    REPOS ||--o{ FILES : repo_id
    FILES ||--o{ SYMBOLS : file_id
    FILES ||--o{ IMPORTS : file_id
    SYMBOLS |o--o{ IMPORTS : resolved_symbol_id
    SYMBOLS ||--o{ EDGES : source_id
    SYMBOLS |o--o{ EDGES : target_id
    FILES ||--o{ RATIONALE : file_id
    SYMBOLS |o--o{ RATIONALE : symbol_id
    SYMBOLS ||--o| SYMBOLS_FTS : rowid
    SYMBOLS ||--o{ TRANSITIVE_EDGES : source_id
    SYMBOLS ||--o{ DATAFLOW : symbol
    SYMBOLS ||--o{ TYPE_FACTS : source_id
    EDGES |o--o{ TYPE_FACTS : edge_id
    SYMBOLS ||--o{ ROUTES : handler_id
    SYMBOLS ||--o{ INFERRED_LINKS : "source, target, type, implementer"

    REPOS {
        text id PK
        text name
        text path
        text language
        text git_remote
    }
    FILES {
        text id PK
        text repo_id FK
        text path
        text language
        text hash
        int line_count
        int size
        int mtime
    }
    SYMBOLS {
        text id PK
        text file_id FK
        text name
        text qualified_name
        text kind
        text docstring
        text source "tree_sitter or scip"
    }
    EDGES {
        text id PK
        text source_id FK
        text target_id FK "NULL when ambiguous or unresolved"
        text target_name
        text kind "calls extends implements imports contains"
        text resolution "exact ambiguous unresolved"
        text resolution_basis "tier behind an exact label"
        text ref_name
        text receiver_type
        int call_arity
    }
    IMPORTS {
        text id PK
        text file_id FK
        text imported_path
        text resolved_symbol_id FK
        text local_alias
    }
    TYPE_FACTS {
        text kind "receiver this extends implements abstract"
        text source_id FK
        text edge_id FK "NULL once SCIP replaced the edge"
        int line
        int column
        text member
        text type_name
        text module
        int default_import
        int type_args
    }
    ROUTES {
        text handler_id PK,FK
        int line PK
        text method PK
        text path PK
    }
    INFERRED_LINKS {
        text source_id PK,FK
        int line PK
        int column PK
        text target_id PK,FK
        text member
        text type_id FK
        text impl_id FK
    }
```

`SYMBOLS_FTS` is an FTS5 external-content table over `symbols(name, qualified_name, docstring)`, kept in sync by insert / update / delete triggers. Code has no vectors: it is found by [word search](#45-code-search--word_symbols). The schema still holds `embeddings`, `embeddings_mv` and `term_df`, which a full build leaves empty. Only a build into an empty store, such as every full build, creates `TYPE_FACTS`, `ROUTES` and `INFERRED_LINKS`; a store without them is an older index.

Source: `rust/crates/cairn-store/src/schema.rs`.

### 3.2 Entity relationship — knowledge, memory, derived and operational tables

```mermaid
erDiagram
    OKF_CONCEPT ||--o{ KNOWLEDGE_EMBEDDINGS : doc_id
    OKF_CONCEPT ||--o{ KNOWLEDGE_EDGES : doc_id
    OKF_CONCEPT ||--o{ KNOWLEDGE_CODE_LINKS : doc_id
    MEMORY_CONCEPT ||--o{ MEMORY_EMBEDDINGS : doc_id
    MEMORY_CONCEPT ||--o{ MEMORY_REFS : memory_path
    MEMORY_CONCEPT ||--o{ MEMORY_VALIDITY : concept_id
    REPOS ||--o{ PARSE_ERRORS : repo_id
    REPOS ||--o{ SKIPPED_FILES : repo_id
    REPOS ||--o{ REPO_BUILD_STATE : repo_id

    OKF_CONCEPT {
        text doc_id PK "markdown file with frontmatter in .knowledge"
    }
    KNOWLEDGE_EDGES {
        text doc_id PK
        text related_id PK
        text relation PK
        text kind "extracted inferred"
        text provenance "origin of the link"
    }
    KNOWLEDGE_CODE_LINKS {
        text doc_id PK
        text target_kind PK "symbol file folder"
        text path PK "from the workspace"
        text name PK "qualified name of a symbol"
        int line
        text origin
    }
    MEMORY_REFS {
        text id PK
        text memory_path
        text session_id
        text referenced_at
    }
    MEMORY_VALIDITY {
        text concept_id PK
        text valid_from
        text valid_until
    }
    TOOL_METRICS {
        int id PK
        text tool_name
        text session_id
        int duration_ms
        text status
    }
    BUILD_RUNS {
        int id PK
        text kind
    }
    EVENTS {
        int id PK
        text name "lock_contention semantic_backend empty_result truncate_result"
    }
```

Not drawn as entities because they are single-row or standalone bookkeeping: `SCHEMA_META` (applied migrations, mirrored in `PRAGMA user_version`, and the `entry_links` state row), `CLOSURE_STATE` (`stale` and `depth` markers for the derived indexes), `MEMORY_FAILURE_SIGNATURES` (recurrence gate for `--recurrence-key`).

A rule that explains several of these: **the frontmatter is the durable record, the `knowledge_*` and memory tables are rebuildable indexes**. the link tables are computed from the entry files and the code index, and `cairn knowledge rebuild` recomputes them; `memory_refs` and `tool_metrics` / `events` / `build_runs` are local, best-effort telemetry that survives a rebuild's atomic swap.

Source: `rust/crates/cairn-store/src/schema.rs`, `docs/architecture.md`.

### 3.3 Table inventory

| Group | Tables | Holds |
|---|---|---|
| Core graph | `repos` `files` `symbols` `edges` `imports` | the symbol / call graph; `edges.resolution` plus the three resolver signal columns |
| Type links | `type_facts` `routes` `inferred_links` | TypeScript and JavaScript: declared types per file, NestJS routes, calls through an interface or abstract class |
| Search | `symbols_fts` | FTS5 over symbols (trigger-synced) |
| Vectors | `document_embeddings` `knowledge_embeddings` `memory_embeddings` | dense vectors of documents, knowledge and memories |
| Unused | `embeddings` `embeddings_mv` `term_df` `knowledge_doc_refs` | kept in the schema, not filled by a full build |
| Derived | `transitive_edges` `dataflow` `rationale` | closure, precomputed impact, marker-comment records |
| Knowledge links | `knowledge_edges` `knowledge_code_links` | entry ↔ entry and entry → symbol, file or folder, computed from the entry files and the code index |
| Memory bookkeeping | `memory_refs` `memory_validity` `memory_failure_signatures` | per-session reference credit, bi-temporal validity, failure signatures |
| Ops / telemetry | `build_runs` `tool_metrics` `events` `skipped_files` `parse_errors` `repo_build_state` `schema_meta` `closure_state` | build history, tool health, degradation events, skip and error audits |

Source: `rust/crates/cairn-store/src/schema.rs`.

### 3.4 On-disk layout

```
~/.cairn/                         CAIRN_HOME overrides
  workspaces.json                 workspace absolute path → store key  (sha256(path)[:16])
  config.json                     persisted knobs — written by the dashboard Settings page
  <store-key>/
    .kg                           SQLite: graph + FTS5 + doc vectors + telemetry   (one store per workspace)
    .kg.tmp                       staging store while a full build runs
    .kg.build.lock                flock — one writer at a time
    .kg.probe                     freshness-probe debounce stamp (2 s)
    scip/<lang>.scip              generated SCIP index cache
    .knowledge/                   the OKF bundle
      knowledge/                  knowledge documents
        link-review.json          suggested links, waiting or dropped
      compass/                    module navigation guides
      wiki/                       promoted Wiki-Article pages
      wiki/documents/             imported documents
      memory/{raw,drafts,tribal,archived}/
      _wiki/manifest.json         wiki pipeline intent (never the record of what exists)
      _tasks/                     task + result concepts of the LLM task queue
```

Which store a command uses: `--workspace` → `CAIRN_WORKSPACE` → the nearest registered ancestor of the cwd → the cwd; `CAIRN_DB` / `CAIRN_KNOWLEDGE` override the two files inside it, and `--db` wins over `CAIRN_DB`. A command's knowledge folder is `--knowledge`, else `CAIRN_KNOWLEDGE`, else the `.knowledge` beside `--db`, else the store's.

Source: `docs/architecture.md`, `rust/crates/cairn-cli/src/store_paths.rs`, `rust/crates/cairn-store/src/paths.rs`, `rust/crates/cairn-build/src/scip/mod.rs`.

### 3.5 Staged build and atomic swap

```mermaid
sequenceDiagram
    autonumber
    participant CLI as cairn build (CLI)
    participant B as cairn-build
    participant S as cairn-store swap.rs
    participant T as .kg.tmp (staged)
    participant L as .kg (live)

    CLI->>S: build_lock — flock, non-blocking
    CLI->>B: build_graph_with(before_swap)
    B->>T: scan → parse → insert → resolve → derive
    CLI->>T: before_swap — closure rebuild + WAL checkpoint (--staging)
    S->>L: ATTACH the old store as srcdb
    S->>T: copy build_runs, events, tool_metrics
    S->>T: carry document, knowledge and memory vectors (code vectors stay behind)
    S->>L: wal_checkpoint(TRUNCATE), drop -wal / -shm
    S->>L: rename .kg.tmp over .kg — atomic on unix
    Note over L: document, knowledge and memory vectors survive a rebuild
```

Source: `rust/crates/cairn-store/src/swap.rs`, `rust/crates/cairn-build/src/builder.rs`.

### 3.6 Concurrency rules

| Rule | Consequence |
|---|---|
| One writer at a time: builds, incremental writers and sync repair take `build_lock` (flock, non-blocking) | A second writer fails fast with "Cannot acquire build lock" instead of racing the swap |
| `cairn embed` re-takes the lock per batch through a `StorePin` | A long embedding run interleaves with builds instead of blocking them |
| A `StorePin` aborts with "store replaced" when the file identity changes | A writer can never keep writing into a store a swap has just retired |
| Tool calls lease a connection from a pool that is store-identity aware — a read-only flavour for reads, a primary one for the write tools | A `--read-only` daemon cannot land writes, and a swapped-in store retires the pooled connections |
| WAL + 5 s busy timeout; the swap is a rename | Readers keep serving the old inode while the new store lands |

Source: `docs/architecture.md`, `docs/indexing.md`, `rust/crates/cairn-store/src/{conn,swap}.rs`.

---

## 4. Data out — getting answers back (flows F2, F3, F7)

### 4.1 Query layer map

```mermaid
flowchart LR
    subgraph entry["Entry — one core, three fronts"]
        MCP["MCP tools<br/>cairn-daemon tools.rs::dispatch"]
        CLI["CLI commands<br/>cmds_core/"]
        DASH["Dashboard · VS Code extension<br/>dashboard/data.rs · /editor/*"]
    end

    subgraph tools["cairn-query tool modules"]
        NAV["tools_nav.rs<br/>find_definition · get_callers<br/>get_callees · impact_analysis"]
        FLOW["tools_flow.rs<br/>explore · trace_flow · path<br/>cross_repo_deps · visualize_graph"]
        UNI["search.rs + search/<br/>search — code · docs · memory<br/>one fused list"]
        SRCH["word_search.rs<br/>word_symbols — code ranking<br/>keyword_symbols for names and wildcards"]
        REPO["tools_repo.rs<br/>repo_map · file_api"]
        FED["tools_federation.rs<br/>registry walk · store classification"]
        KM["tools_documents/ · tools_km/<br/>passages · knowledge docs · memories"]
        BLAST["blast.rs<br/>diff-seeded blast radius"]
        LINKS["entry_links/read.rs<br/>entries linked to code"]
        GREP["grep.rs<br/>regex over indexed files,<br/>grouped by innermost symbol"]
    end

    subgraph core["graph.rs + graph/ — the traversal core"]
        DEF["find_definition ladder<br/>exact name → qualified name → substring"]
        CALL["get_callers / get_callees<br/>precise by symbol id, fuzzy by name"]
        IMP["impact_analysis<br/>closure fast path, else DFS"]
        TR["trace_flow · symbol paths"]
        XR["cross_repo_deps"]
        VIZ["viz builders<br/>symbol · impact · module · repo · deps"]
    end

    T[(".kg tables<br/>symbols · files · edges · imports · transitive_edges<br/>dataflow · routes · inferred_links · knowledge_code_links")]

    MCP & CLI --> NAV & FLOW & UNI & REPO
    CLI --> BLAST & GREP
    CLI -- "pack seeds" --> SRCH
    DASH --> VIZ
    DASH --> T
    NAV --> DEF & CALL & IMP
    FLOW --> CALL & IMP & TR & XR & VIZ
    FLOW -- "explore" --> SRCH
    FLOW -- "explore: Knowledge" --> LINKS
    MCP & CLI -- "impact: Knowledge" --> LINKS
    DASH --> LINKS
    LINKS --> T
    UNI -- "code layer" --> SRCH
    UNI -- "all stores" --> FED
    UNI -- "include_callers" --> CALL
    UNI -- "docs · memory layers" --> KM
    BLAST --> IMP
    DEF & CALL & IMP & TR & XR & VIZ --> T
    SRCH --> T
    GREP --> T
```

`impact_analysis` is the one that changes shape with the store: with precise, structural-only traversal whose depth is under the closure's *recorded* built depth (a closure recording no depth counts as built to the default) and a fresh `closure_state` marker it answers from `transitive_edges` in O(1) per hop; otherwise it walks callers depth-first with memoization, marking cycles, then appends cross-repo dependents. `cairn blast` seeds the same radius from a `git diff` (deleted files → all their symbols; hunks → the smallest enclosing symbol) at depth 10.

Source: `rust/crates/cairn-query/src/{search,tools_nav,tools_flow,word_search,tools_search,tools_repo,tools_federation,blast,grep,graph,entry_links}.rs`, `rust/crates/cairn-query/src/search/`.

#### `explore` — what the recommended first call aggregates

```mermaid
flowchart TD
    Q["explore(query)"] --> S1["1 · word seeds — the first 20 word-search hits<br/>an accepted path answers first"]
    S1 --> S3["2 · one-hop callers and callees per seed<br/>precise edges, 20 per direction, deduped<br/>then inferred links in their own block"]
    S3 --> S4["3 · verbatim source spans<br/>up to 400 lines, read from the workspace"]
    S4 --> S5["4 · blast radius per seed<br/>impact to depth 2 — top 5 callers and the repos they live in"]
    S5 --> S6["5 · dispatch<br/>ambiguous-resolution edges"]
    S6 --> S7["6 · knowledge — entries linked to the seeds or their files<br/>at most 5 shown"]
    S7 --> S8["7 · tribal memory — up to 3 not already under knowledge<br/>plus rationale markers on the seeds"]
    S8 --> OUT["one text answer<br/>+ memory_refs credit when the store is writable"]
```

Its limits are deliberate, and each one names the tool to escalate to: depth-2 blast radius → `impact_analysis`; unordered neighbourhood → `trace_flow`; only linked or word-matched entries → `search` with `scope=memory` or `scope=docs`; word-based seeds → `search`.

Source: `rust/crates/cairn-query/src/{tools_flow,word_search}.rs`, `rust/crates/cairn-query/src/entry_links/read.rs`.

### 4.2 Retrieval pipeline — `search`

```mermaid
flowchart TD
    Q["search(query, mode, scope, limit, threshold)<br/>CLI cairn search · MCP search"] --> V{"Valid?<br/>mode · scope · limit 1–1000 · threshold 0.0–1.0<br/>no semantic mode with scope code"}
    V -- no --> U["usage error naming the flag<br/>CLI exit 2 · MCP error result"]
    V -- yes --> RC{"scope code or all, mode hybrid,<br/>cache on, an accepted path matches?"}
    RC -- "yes, scope code" --> CH["the path's symbols are the hits<br/>Cached: line naming the memory"]
    RC -- "no, or scope all" --> EM{"may use vectors?<br/>no in keyword mode, for scope code, or in a<br/>default search without documents,<br/>knowledge and memories"}
    EM -- no --> L
    EM -- yes --> E1["embed the query once<br/>hash 256-d · server POST /embeddings · native bge-m3"]
    E1 -- "embedded" --> L
    E1 -. "backend unavailable · embed error · no vectors" .-> FB{"mode"}
    FB -- hybrid --> NOTE["note naming the backend and reason<br/>keyword lists only"] --> L
    FB -- semantic --> FAIL["error naming the backend and reason<br/>CLI exit 1 · MCP error result"]
    L["Rank each layer in scope — top max(50, limit) per list"] --> LC["code · word_symbols (--kind, * wildcards)<br/>left out in semantic mode, with a note"]
    L --> LD["docs · passages and knowledge documents (keyword + vector)<br/>generated pages: keyword only"]
    L --> LM["memory · lexical + vector legs<br/>tier · as_of · superseded filters"]
    LM --> MV["memory vote list (scope with code)<br/>verified tribal memories vote for the code<br/>candidates they reference · weight 0.5"]
    LC & LD & LM & MV --> F["weighted RRF, k = 60<br/>score(id) = Σ weight / (60 + rank)<br/>ties by id ascending"]
    F --> EX["scope code: exact names first<br/>scope all: accepted-path hits pinned first"]
    EX --> T["truncate to limit · neighbors with include_callers<br/>each hit: layer · prefixed id · via · boosted_by"]
    T --> R["render text (CLI or MCP spelling) or JSON<br/>no hit → No results for 'QUERY'."]
```

One ranking path serves both surfaces: `cairn search` and the MCP `search` tool build the same `SearchRequest`, and only the flag spelling in notes differs. Every hit carries a prefixed id — `sym:`, `doc:PAGE#N`, `know:`, `wiki:`, `mem:` — and `via` names the lists that held it (`keyword`, `vector`, `memory`, `cache`); a code hit never shows `vector`. `score` is the fused RRF number: compare ranks, not absolute values. In the default search of a workspace without documents, knowledge and memories nothing is embedded and no note speaks of vectors. With the hash backend, results ranked by vectors add a note that its vectors reflect token overlap only. `explore` and `cairn pack` take their seeds from word search.

Source: `rust/crates/cairn-query/src/search.rs`, `rust/crates/cairn-query/src/search/{request,code,docs,pages,memory,votes,fuse,cache,render}.rs`, `rust/crates/cairn-query/src/word_search.rs` (`word_symbols`).

### 4.3 Embedding backend resolution

```mermaid
flowchart LR
    V["CAIRN_EMBED_BACKEND<br/>env, else config.json · default local"] --> B{"value"}
    B -- "local · hash" --> H["Hash<br/>deterministic 256-dim<br/>no network, no model"]
    B -- "server · omlx · ollama" --> S["Server<br/>OpenAI-compatible<br/>omlx → 127.0.0.1:8000/v1<br/>ollama → 127.0.0.1:11434/v1"]
    B -- native --> N["Native bge-m3<br/>only in local-embed builds"]
    S --> P{"GET /models within 2 s<br/>lists CAIRN_EMBED_SERVER_MODEL?"}
    P -- yes --> OK["Server backend"]
    P -- no --> U["Unavailable → install hint"]
    N --> W{"model cache warm?"}
    W -- yes --> OK2["Native backend"]
    W -- "no, or feature off" --> H
```

Only documents, knowledge and memories are embedded; code never is. The default backend needs nothing installed, which is why `cairn embed` works offline — and why `cairn doctor` reports the hash backend as a WARN: real semantic quality starts when an embeddings server is configured.

Source: `rust/crates/cairn-embed/src/lib.rs` (`resolve_backend`, `probe_server`), `rust/crates/cairn-embed/src/embed_native.rs`.

### 4.4 Embedding documents, knowledge and memories — `cairn embed`

```mermaid
flowchart LR
    S["cairn embed"] --> REAP["remove vectors of deleted files<br/>kept with --no-reap"]
    REAP --> ANY{"any documents, knowledge<br/>or memories in the bundle?"}
    ANY -- no --> NONE["Nothing to embed · exit 0"]
    ANY -- yes --> ENV["resolve the backend<br/>backend + model stamp"]
    ENV --> SEL["collect texts without a current vector<br/>passages · knowledge documents · memories"]
    SEL --> BATCH["embed per batch (default 64 texts)<br/>no lock while waiting for the backend"]
    BATCH --> UPS["store the batch in one transaction<br/>under the build lock"]
    UPS --> SUM["per corpus: embedded · up to date · failed · removed"]
```

Only missing or outdated texts are sent, so a second run embeds nothing. A text that the backend rejects counts as failed and the run goes on; a backend that stops ends the run with exit 1, keeps the finished vectors and says how many texts are left. Imported documents are read from their stored pages. `cairn knowledge import` (and its alias `wiki import`), `knowledge embed` and `memory embed` store the same vectors for their own corpus.

Source: `rust/crates/cairn-build/src/{embed_pass,embeddings}.rs`, `rust/crates/cairn-query/src/tools_documents/import.rs`, `rust/crates/cairn-cli/src/cmds_core/semantic_embed.rs`.

### 4.5 Code search — `word_symbols`

```mermaid
flowchart LR
    P["word_symbols(query, kind, limit)"] --> Q1{"one name with *?"}
    Q1 -- yes --> KW["keyword_symbols<br/>wildcard match on names"]
    Q1 -- no --> W["query words<br/>split · drop common words · stem"]
    W --> Q2{"a word left?"}
    Q2 -- "no" --> E["one name: keyword_symbols<br/>several: the empty answer"]
    Q2 -- yes --> SC["score every symbol that holds a word<br/>name · path · qualified name · doc comment<br/>rare words count more · modules count less"]
    SC --> O["exact names, then score, then location<br/>cut to limit"]
    O --> R["code ranking<br/>one name below the limit also gets<br/>the keyword_symbols rows"]
```

A word is a run of letters or digits; upper and lower case are equal, and a name is also split at `_` and where its case changes, so "delete article" finds `deleteArticle`. There is no table for this: every query reads the symbol and file rows once, so an index of any age answers alike. This one ranking answers `search`, `explore` and `cairn pack`; in `search` and `explore` the workspace's business terms add rewordings of the query. `keyword_symbols` matches names over FTS5 (BM25) with a `LIKE` fallback.

Source: `rust/crates/cairn-query/src/word_search.rs` (`word_symbols`), `rust/crates/cairn-query/src/tools_search.rs` (`keyword_symbols`), `rust/crates/cairn-query/src/tools_flow/terms.rs` (`code_symbols`).

### 4.6 Federation — `search --all-stores`

```mermaid
flowchart TD
    Q["search(query, all_stores)"] --> R["Read the registry<br/>~/.cairn/workspaces.json → every registered store"]
    R -- "none registered" --> X1["error: No stores are registered."]
    R --> C{"Classify and open each store read-only"}
    C -- "missing · unindexed · schema mismatch · locked" --> DROP["a note and an errors entry — never fatal"]
    C -- ok --> KW["word_symbols in that store"]
    KW --> F["Fuse every store's code lists — weighted RRF, k = 60<br/>each hit tagged with its owning workspace"]
    DROP -. "no store searchable" .-> X2["error: No store could be searched."]
    F --> OUT["Truncate to limit<br/>+ the errors of unsearched stores"]
```

`--all-stores` searches the code layer only: no vectors, no route cache, no memory votes; `semantic` mode is refused, as for every code-only search. The CLI `cairn search --all-stores` and MCP `search` with `all_stores=true` run the very same walk (`run_all_stores`), so the two fronts cannot drift. `cross_repo_deps` is the structural cousin: an `imports` row whose path resolves to another repo's namespace is a dependency; the reverse direction gives dependents. `CAIRN_REPO_NAMESPACES` overrides the namespace table wherever one is resolved: the CLI, the MCP `impact_analysis` and `cross_repo_deps` tools, the dataflow build and the knowledge tools.

Source: `rust/crates/cairn-query/src/search/stores.rs`, `rust/crates/cairn-query/src/word_search.rs`, `rust/crates/cairn-query/src/tools_federation.rs` (`registered_stores`, `classify_store`), `rust/crates/cairn-query/src/graph/cross_repo.rs` (`resolve_namespaces`), `rust/crates/cairn-store/src/paths.rs`, `docs/flows/business-flows.md` (F7).

---

## 5. Surfaces

### 5.1 Daemon lifecycle

```mermaid
stateDiagram-v2
    [*] --> NotRunning
    NotRunning --> Starting: cairn connect · cairn serve start
    Starting --> Serving: /healthz answers with the same store_id
    Starting --> NotRunning: never turns healthy → unload the launchd job
    Serving --> Serving: connect reuses it (store_id and version match)
    Serving --> Restarting: connect sees a version ≠ CARGO_PKG_VERSION
    Restarting --> Serving: stop, then start with the remembered bind
    Serving --> Unhealthy: pid alive but no /healthz, or stray daemons
    Serving --> NotRunning: cairn serve stop (unload, terminate, sweep strays)
    Unhealthy --> NotRunning: cairn serve stop
```

One daemon process serves one workspace's store, and every client of that workspace shares it: `cairn connect` refuses to reuse a daemon that is serving a different store. On macOS it persists as a launchd LaunchAgent (`~/Library/LaunchAgents`, log under `~/Library/Logs`). A keyless non-loopback bind is refused before any plist is written.

Source: `rust/crates/cairn-daemon/src/lifecycle.rs`, `rust/crates/cairn-cli/src/{cmds_serve,cmds_connect}.rs`.

### 5.2 `cairn connect` — reuse, restart or start

```mermaid
sequenceDiagram
    autonumber
    participant U as cairn connect
    participant D as daemon /healthz
    participant L as lifecycle.rs

    U->>D: GET /healthz
    D-->>U: store_id · version · read_only · degradations
    alt serving a different store
        U-->>U: abort — a daemon serving a foreign workspace is refused, not adopted
    else version differs from the running binary
        U->>L: run_stop
        U->>L: ensure_daemon_running
    else not running
        U->>L: take mcp-connect.lock (wait up to 150 s)
        U->>L: sweep_strays
        U->>L: ensure_daemon_running(port, host, api_key, allow_writes)
        L-->>U: pid + http://127.0.0.1:9876/mcp
    else same store, same version
        U-->>U: reuse — nothing is started
    end
```

Source: `rust/crates/cairn-cli/src/cmds_connect.rs`, `rust/crates/cairn-daemon/src/{lifecycle,healthz}.rs`.

### 5.3 MCP request path and tool layers

#### One `tools/call`, end to end

```mermaid
sequenceDiagram
    autonumber
    participant A as AI agent
    participant G as bearer_gate (axum)
    participant S as rmcp StreamableHttpService
    participant C as CairnServer
    participant D as tools.rs dispatch
    participant Q as cairn-query
    participant DB as .kg (pooled connection)

    A->>G: POST /mcp — initialize
    G->>S: credentials checked (GET /healthz is exempt)
    S-->>A: session id header
    A->>G: POST /mcp — tools/list
    S->>C: list_tools
    C-->>A: the 19 tool definitions
    A->>G: POST /mcp — tools/call explore
    S->>C: call_tool, on a blocking thread
    C->>D: name + args + ToolCtx (read_only, writes_allowed, session_id)
    D->>D: write tool? refuse unless keyed or started with --allow-writes
    D->>DB: lease a read-only or primary connection (identity-checked)
    D->>Q: the cairn-query port function
    Q-->>D: text
    D-->>C: result
    C->>DB: one tool_metrics row + events (best-effort)
    C-->>A: text + structuredContent, truncated at 60 000 chars
```

Two details that prevent whole classes of bugs:

- **The connection pool is store-identity aware.** Two slots (read, primary) park up to 8 idle connections each; a lease is reused only while the file identity still matches, so a build that swapped the store in underneath the daemon can never leave it serving the retired inode.
- **The result cap is a contract.** `CAIRN_MAX_RESULT_CHARS` (default 60 000) truncates at the last newline and appends a notice; the golden replay harness applies the same cap.

Source: `rust/crates/cairn-daemon/src/{server,tools,conn_pool,auth,healthz}.rs`.

#### The 19 tools by layer

| Layer | Count | Tools | Implemented in |
|---|---|---|---|
| Search | 1 | `search` — code, docs and memory in one ranked list; `all_stores` spans every registered store | `search.rs` `search/` |
| Graph | 10 | `explore` `find_definition` `get_callers` `get_callees` `impact_analysis` `repo_map` `file_api` `cross_repo_deps` `visualize_graph` `path` | `tools_nav.rs` `tools_flow.rs` `tools_repo.rs` |
| Knowledge base + compass | 4 | `get_compass` `wiki_read` `trace_flow` `generate_flow` | `tools_km/` `tools_documents/` `tools_flow.rs` |
| Memory | 1 | `record_memory` (recall is `search` with `scope=memory`) | `tools_km/` |
| Knowledge docs | 3 | `knowledge_add` `knowledge_status` `trace_workflow` (document search is `search` with `scope=docs`) | `tools_km/` |

Document removal (`cairn knowledge remove`), wiki generation (`cairn wiki generate`) and the memory lifecycle and maintenance verbs (evolve, promote, demote, forget, decay, purge…) are **CLI-only** on purpose — they are bulk operations an agent should not trigger mid-conversation.

Source: `docs/mcp-tools.md`, `rust/crates/cairn-daemon/src/tools.rs` (`catalog`).

#### The write gate

```mermaid
flowchart LR
    T["tools/call"] --> W{"One of the 4 write tools?<br/>record_memory · knowledge_add<br/>knowledge_status · generate_flow"}
    W -- no --> R["Lease a read-only connection<br/>— explore and search credit memory_refs<br/>through the primary pool when the store is writable"]
    W -- yes --> G{"Daemon keyed,<br/>or started with --allow-writes?"}
    G -- no --> X["Refused — keyless and read-gated"]
    G -- yes --> G2{"Store opened with --read-only?"}
    G2 -- yes --> X
    G2 -- no --> P["Lease a primary connection"]
    P --> OK["Land the write<br/>under the bundle lock, with a log.md entry"]
```

The key resolves in order: an explicit `--api-key`, then `CAIRN_MCP_API_KEY`, then `CAIRN_HOME/mcp-api-key`. It is compared in constant time. A keyless daemon refuses to bind off loopback before it writes a launchd plist, and `GET /healthz` answers everyone (the full store path only to authenticated peers).

Source: `rust/crates/cairn-daemon/src/{tools,auth,server}.rs`, `docs/mcp-tools.md`.

### 5.4 CLI command tree

Three families are flattened into one top level (`cli.rs` → `Command::{Core, Knowledge, System}`); the root help groups them (`help.rs`) and a test pins that every visible command is in exactly one section.

| Help section | Commands |
|---|---|
| **Graph store** | `init` `index` `census` `build` `update` `sync` `import-scip` `checkpoint` `embed` `dataflow` (build · lookup) |
| **Query the graph** | `def` `callers` `callees` `search` `grep` `path` `impact` `blast` `deps` `map` `tree` `stats` |
| **Understand & review** | `context` `story` `pack` `rationale` `review` `viz` |
| **Knowledge & memory** | `knowledge` `memory` `wiki` `compass` `skill` `task` `validate` `validate-paths` `verify` |
| **System** | `config` `doctor` `status` `metrics` `report` `connect` `dashboard` `serve` `hooks` `install-agents` `uninstall-agents` `uninstall` `upgrade` `version` |

Global flags: `--color auto|always|never`. A bare `cairn` prints help and exits 2.

Subcommand families:

| Command | Subcommands |
|---|---|
| `serve` | `run` (foreground) · `start` · `stop` · `status` · `restart` |
| `hooks` | `install` · `uninstall` · `run <entrypoint>` |
| `knowledge` | `add` `import` `ingest` `rebuild` `islands` `related` `suggest` `review` `chain` `list` `embed` `impact` `remove` `status` `export` · `workflow add\|trace\|sync` |
| `memory` | `record` `reflect` `evolve` `timeline` `capture` `list` `stats` `digest` `promote` `decay` `embed` `batch-critic` `forget` `demote` `purge` `consolidate` `share` `check` |
| `wiki` | `generate` `status` `retry` `export` `enrich` |
| `compass` | `generate` `list` `validate` `gaps` `flow` |
| `skill` | `generate` |
| `task` | `list` `show` `claim` `complete` `drop` |

Source: `rust/crates/cairn-cli/src/{cli,help}.rs`, `rust/crates/cairn-cli/src/cmds_{core,knowledge,system}.rs`.

### 5.5 Agent integration — how coding agents get wired to cairn

```mermaid
flowchart TD
    A["cairn install-agents<br/>pick clients · scope (workspace or global) · force · git hooks"] --> HUB["Write the shared hub<br/>.agents/  (in the workspace or in ~)<br/>skills/cairn · 6 slash commands<br/>agent: flow-analyst"]
    HUB --> C["Per-client registration<br/>MCP entry → http://127.0.0.1:9876/mcp, plus a bearer key"]
    C --> C1["Claude Code<br/>.mcp.json · .claude/settings.json hooks · CLAUDE.md"]
    C --> C2["Cursor<br/>.cursor/mcp.json · rules · subagents · hooks.json"]
    C --> C3["Droid<br/>droid mcp add · .factory/mcp.json"]
    C --> C4["ZCode<br/>.zcode/config.json"]
    C --> C5["Gemini (agy)<br/>~/.gemini/config/mcp_config.json"]
    C --> C6["OpenCode · Kilo · omp<br/>opencode.json · kilo.json · .omp/mcp.json"]
    C --> C7["Claude Desktop<br/>never written — a documented no-op"]
    C1 & C2 & C3 & C4 & C5 & C6 & C7 --> V["Verify — re-read each JSON,<br/>find the cairn entry, probe /healthz"]
    V --> G["Git hooks: post-commit · post-checkout →<br/>cairn update --repo R --diff-ref RANGE"]
```

Skill files and agents live once in the hub; clients that can symlink into it do, the rest get copies. `.agents/.cairn-manifest.json` records every file an install wrote, its kind (`file`, `link` or `copy`), the cairn version and a SHA-256, so `cairn install-agents --refresh` updates unchanged files, keeps hand-edited ones and removes the ones a release stopped shipping. `cairn doctor --fix` repoints registrations that still point at the removed stdio or SSE transports.

Agent hook entrypoints (`cairn hooks run <entrypoint>`):

| Entrypoint | Runs | Purpose |
|---|---|---|
| `post_edit` | `cairn update [--file P]` | keep the graph fresh while the agent edits |
| `session_start` | install manifests read for drift, then `cairn memory digest --limit 5` → printed as context | ask the user to refresh agent files older than the binary; recall recent memory and list pending drafts at the start of a session |
| `session_end` | transcript → `cairn memory capture --session-transcript-stdin --session-id S` | save what the session learned as pending drafts for `memory review` |
| `post_tool_failure` | `cairn memory record mistake … --confidence 0.3 --recurrence-key K` | record a mistake, gated against repeats |
| `pre_search` | read-only symbol lookup, no child process | `PreToolUse` on `Grep\|Glob`: hint `cairn def` / `story` / `search` as `additionalContext`, never block |

Every cairn child a hook runner spawns carries `CAIRN_HOOK_CHILD=1`, and `hooks run` exits 0 without work when that variable is set — a hook can never recurse into itself.

Source: `rust/crates/cairn-cli/src/{cmds_agents,agent_hooks,agent_templates}.rs`, `rust/crates/cairn-cli/src/agent_install/`.

### 5.6 Dashboard

```mermaid
flowchart TD
    B["Browser<br/>VS Code extension"] -- "?store=key" --> H{"Host allowlist — loopback only"}
    H -- "other host" --> F403["403"]
    H -- loopback --> SEL["Resolve the store selection<br/>against the workspaces.json registry"]
    SEL --> ST[("Open .kg read-only<br/>and read .knowledge/ directly<br/>— the dashboard never talks to the daemon")]
    ST --> V1["Orientation<br/>/ · /workspaces · /projects · /health"]
    ST --> V2["Graph<br/>/graph · /palette"]
    ST --> V3["Usage<br/>/history · /tokens · /chains<br/>(tool_metrics · build_runs)"]
    ST --> V4["Knowledge<br/>/memory · /tasks · /knowledge · /wiki<br/>(bundle concepts · knowledge_edges · knowledge_code_links)"]
    ST --> V5["Index<br/>/embeddings · /database · /settings"]
    ST --> ED["Editor JSON — the extension's contract<br/>/editor/status · /editor/symbol · /editor/file"]
    V5 -- "POST /settings/save<br/>cross-site guard · refused under CAIRN_READ_ONLY" --> CFG["~/.cairn/config.json<br/>8 embedding and telemetry keys — the only write"]
```

`cairn dashboard [--db] [--host 127.0.0.1] [--port 8765]` rejects a non-loopback host outright, and the Host allowlist middleware covers every route — a foreign Host header gets a 403 regardless of the path. Every view opens the store itself with a read-only connection and renders through minijinja with assets embedded in the binary at build time; nothing is fetched at runtime. Markdown rendering allowlists link targets (`http(s)://`, site-relative, `#` fragments), CSV export neutralizes formula-leading cells, a store that is not a cairn SQLite database renders an "unreadable" page, and Settings writes are guarded against cross-site requests, validate the base URL against the engine's loopback rule, and require confirming a base-URL change. The startup banner prints after the bind, so `--port 0` reports the port actually bound.

The VS Code extension contributes **no commands**. On startup it probes `/editor/status`: if a dashboard already answers it adopts it, otherwise it spawns `cairn dashboard` for that workspace root and polls for up to 15 s. Hovers (depth 2), code lenses (depth 1) and the compass panel are all reads of those three frozen endpoints, and the extension never kills a server it did not start.

Source: `rust/crates/cairn-cli/src/cmds_dashboard.rs`, `rust/crates/cairn-cli/src/dashboard/{mod,data,kb,settings,workspaces,assets}.rs`, `extensions/vscode/src/{server.ts,extension.ts}`.

### 5.7 `cairn pack` — a token-budgeted context block

```mermaid
flowchart LR
    T["cairn pack --task T --budget N"] --> S["1 · seeds (at most 10)<br/>the first word-search hits for the task"]
    S --> X["2 · expand<br/>precise 1-hop callers and callees (at most 8 each)"]
    X --> R["3 · rank<br/>seeds first in search order, then<br/>neighbors by transitive_edges in-degree"]
    R --> E["4 · enrich each symbol<br/>source (40-line cap) · blast radius to depth 2<br/>+ 1 compass excerpt · top-3 memories"]
    E --> FIT["5 · fit the budget (chars / 4 per token)<br/>compass and memories first, then source by rank<br/>the first item that does not fit stops admission"]
    FIT --> OUT["render — header lists task · budget · kept · dropped<br/>--json for the structure"]
```

Source: `rust/crates/cairn-cli/src/pack.rs`.

---

## 6. Knowledge

### 6.1 The OKF bundle and its indexes

```mermaid
flowchart LR
    subgraph bundle[".knowledge/ — the OKF bundle (durable, human-readable)"]
        direction TB
        CONCEPT["Concept = markdown + YAML frontmatter<br/>type · title · description · resource · tags<br/>concept_id · status · extensions"]
        D["knowledge/<br/>business documents"]
        DOC["wiki/documents/<br/>imported documents"]
        C["compass/<br/>module navigation guides"]
        W["wiki/pages/<br/>promoted Wiki-Article concepts"]
        M["memory/{raw,drafts,tribal,archived}/"]
        TQ["_tasks/<br/>task and result concepts"]
        MAN["_wiki/manifest.json<br/>pipeline intent only"]
        LOG["log.md + .okf.lock<br/>write journal · mutation lock"]
        REVIEW["link-review.json<br/>waiting and dropped suggestions"]
    end

    subgraph kg[".kg — rebuildable indexes and telemetry"]
        direction TB
        KE["knowledge_embeddings<br/>knowledge_edges · knowledge_code_links"]
        ME["memory_embeddings · memory_refs<br/>memory_validity"]
        GR["symbols · files · edges<br/>the critic's ground truth"]
    end

    TOOLS["cairn-query<br/>tools_km · entry_links · tools_wiki · tasks · ingest"]

    TOOLS -- "every mutation — flock, atomic write, log.md append" --> CONCEPT
    D -- "entry links · embed" --> KE
    DOC -- "entry links · embed" --> KE
    M -- "entry links" --> KE
    GR -- "code links" --> KE
    M -- "memory embed · search credits refs" --> ME
    TOOLS -- "verifies every file and symbol reference" --> GR
```

Everything durable in the knowledge layer is a markdown file you can read, diff and edit by hand, except `link-review.json`, which holds the suggested links that wait or were dropped. The SQLite tables beside it are indexes: delete them and `cairn knowledge rebuild` plus `cairn embed` bring the links and vectors back. Concept files are written atomically (temp file, then rename), every mutation takes an advisory flock on `.okf.lock`, and each one appends a line to `log.md`.

Imported documents, knowledge documents and memories are the **entries** of one graph; promoted memories count, pending and draft memories and generated pages do not. `entry_links` links an entry to what its text and fields name, other entries and indexed code alike, and records the origin of each link. The links follow every command that writes an entry, and `index`, `build`, `update` and `sync` pick up hand edits and changed code. An agent can propose more with `cairn knowledge suggest`; they wait in `link-review.json` until the user accepts or drops them with `cairn knowledge review`.

Source: `rust/crates/cairn-query/src/tools_km/{bundle,concept,entries,link_review}.rs` (`Bundle`, `Concept`, `BundleLockGuard`), `rust/crates/cairn-query/src/entry_links/`, `docs/mcp-tools.md`.

### 6.2 Memory lifecycle

**Tiers are directories.** A memory's file location *is* its tier, and the tier is a pure function of a score that can be recomputed from the graph at any time:

```
score = 0.30 · graph_verification     fraction of backticked file / symbol refs that exist in the graph
                                          (a body with no refs scores 0.5, not 0)
      + 0.25 · cross_session_refs     how many distinct sessions recalled it
      + 0.20 · agent_confidence        what the recording agent asserted
      + 0.15 · critic                  0.5 until an LLM critic is wired in
      + 0.05 · freshness
      + 0.05 · reinforcement           recalled again recently

tier_for_score:   < 0.3 → raw        0.3 – 0.5 → drafts        ≥ 0.5 → tribal
```

```mermaid
stateDiagram-v2
    [*] --> raw: record_memory scores below 0.3, or reads as session bookkeeping
    [*] --> drafts: record_memory scores 0.3 to 0.5
    [*] --> tribal: record_memory scores 0.5 or more
    [*] --> pending: memory capture saves what a session extracted
    pending --> tribal: memory review --keep
    pending --> [*]: memory review --drop · expiry after 14 days
    drafts --> tribal: batch_critic at 0.5 or more · evolve · consolidate
    raw --> tribal: consolidate merges same-title raw memories
    tribal --> drafts: demote, to any lower tier
    drafts --> raw: demote
    raw --> archived: decay after 7 days · demote
    drafts --> archived: batch_critic below 0.3 · demote
    tribal --> archived: decay when unrecalled for 90 days · demote
    tribal --> promoted: memory promote into compass/ or wiki/features/
    archived --> [*]: purge after N days, file and rows deleted
    state "superseded, memory_is_latest = false" as SUP
    raw --> SUP: an explicit supersedes id replaces it
    drafts --> SUP: an explicit supersedes id replaces it
    tribal --> SUP: an explicit supersedes id replaces it
```

`pending` is not a scored tier: drafts the `session_end` hook extracts wait there, outside default search results, the digest, the path cache and supersession checks, until `cairn memory review` keeps or drops them (`search` with `scope=memory` and `tier=pending` lists them). The `session_start` hook prints them and asks the agent to review them with the user.

Three rules keep the store honest:

- **Supersession needs an explicit id.** A new memory with the same type and title only *reports* `possible_duplicate`; it replaces an older one only when the caller passes `supersedes`, and only if that target is the latest of its type.
- **Recall is reinforcement.** An MCP `search` whose scope includes memory writes a `memory_refs` row for every tribal hit it surfaces (keyed by session id), and so does `explore`, which raises the score and resets the decay clock. A memory nobody recalls drifts to `archived`.
- **Stance is derived, not declared.** `reflect` recomputes each memory's stance — `preferred` when all its refs verify, `tentative` when verification dropped, `contested` when a superseding peer shares a verified symbol — without moving tiers.

The memory layer of `search` is hybrid: a lexical substring search over the bundle, broadened when it returns 2 hits or fewer, and a cosine leg over `memory_embeddings`, both fused into the one search list by RRF (k = 60) and filtered point-in-time by `as_of`.

Source: `rust/crates/cairn-query/src/tools_km/{memory,memory_capture,memory_search,memory_lifecycle,scoring}.rs` (`capture_memory`, `compute_score`, `tier_for_score`, `search_memory`, `decay`, `batch_critic`, `reflect_store`), `docs/flows/business-flows.md` (F6).

### 6.3 Searching the knowledge layers — `search` with scope `docs` and `memory`

```mermaid
flowchart TD
    Q["search(query, scope)"] --> S{"Scope"}
    S -- "docs · all" --> D["docs layer"]
    S -- "memory · all" --> M["memory layer"]
    S -- "code · all" --> C["code layer"]
    D --> DP["imported passages — doc:PAGE#N<br/>keyword + vector rankings"]
    D --> DK["knowledge/ documents — know:<br/>keyword + vector rankings"]
    D --> DW["generated pages, wiki/pages/ and compass/ — wiki:<br/>keyword ranking only; semantic mode skips them with a note"]
    M --> MR["memories — mem:<br/>lexical + vector legs · tier · as_of · superseded"]
    MR -- "verified tribal voters, scope with code" --> MV["memory vote list<br/>lifts the code hits a memory references · weight 0.5"]
    C --> CL["symbols — sym:<br/>word search; none in semantic mode"]
    DP & DK & DW & MR & MV & CL --> F["one fused list, weighted RRF (k = 60)<br/>each hit names its layer; boosted_by names the voting memories"]
    F --> NEXT["drill down: wiki_read opens a doc: hit by page id and heading path<br/>get_compass · explore · find_definition for the rest"]
```

A bundle that does not exist leaves the docs and memory layers out with a `layer unavailable` note, never an error, and a docs store that fails to answer is named in a `docs layer partly unavailable` note while the other stores still rank. Memory votes need a memory that is tribal, the latest revision, not contested and with every file and symbol reference verified; a tentative memory votes at half strength.

Source: `rust/crates/cairn-query/src/search/{docs,pages,memory,votes}.rs`, `rust/crates/cairn-query/src/tools_documents/search.rs`, `rust/crates/cairn-query/src/tools_km/{knowledge_rank,memory_search}.rs`.

### 6.4 LLM task queue and wiki lifecycle

Cairn never calls an LLM, so anything needing LLM-quality prose is a **task**: a concept file under `.knowledge/_tasks/` that an outside agent claims, writes and completes. The queue is file-based — no server, no worker process.

#### The critic loop

```mermaid
sequenceDiagram
    autonumber
    participant AG as Agent (LLM or human)
    participant Q as cairn task / wiki CLI
    participant T as tasks/ over _tasks/
    participant CR as deterministic critic
    participant G as .kg graph
    participant W as .knowledge/wiki/

    Q->>T: wiki generate --llm — page plan + one wiki-page task per page
    AG->>Q: task show id
    AG->>Q: task claim id
    Q->>T: pending → in_progress (claim marker written)
    AG->>AG: write the page, ending in a Sources footer
    AG->>Q: task complete id with the result file
    Q->>CR: ownership check · private-data scrub · run_critic
    CR->>G: does every file and symbol reference resolve?
    alt every reference resolves
        CR-->>Q: passed
        Q->>W: promote as a Wiki-Article concept, sources in frontmatter
        Q->>T: in_progress → done
    else a reference does not resolve
        CR-->>Q: errors
        Q->>T: queue a -revise child task carrying the errors
    end
```

The critic is code, not a model: it checks that every path and symbol the page cites exists in the graph, that the page ends with a `## Sources` footer, and that it is not prose-heavy. A page may be rewritten at most 3 times (`MAX_REVISE_CYCLES`); a claim goes stale after an hour (`CLAIM_STALE_SECONDS`) so an abandoned task can be reclaimed. The critic is skipped for `wiki-catalog`, `doc-link` and `skill-polish` tasks, which have no code references to verify. No new `doc-link` task is queued; completing a waiting one puts its pairs on the review list.

#### Wiki page lifecycle — derived, never stored

```mermaid
stateDiagram-v2
    [*] --> planned: wiki generate derives the deterministic page plan
    planned --> queued: one wiki-page task per page enters _tasks/
    queued --> in_progress: an agent claims the task
    in_progress --> promoted: task complete and the critic passes
    in_progress --> failed: the critic fails and the revise budget is spent
    queued --> dropped: task drop
    in_progress --> dropped: task drop
    failed --> queued: wiki retry re-queues the chain
    promoted --> promoted: wiki enrich queues an append-only extension
```

Two artifacts with disjoint jobs make this safe: `_wiki/manifest.json` records **intent** (pages, seeds, task linkage, queue attempts), while the promoted `Wiki-Article` concepts under `wiki/pages/{repo}/{page_id}` are the **only record of what exists**. `cairn wiki status` derives the state above at read time and also says whether each promoted page is fresh or stale against the repo's current HEAD; a page without promoted content is always `unknown`. With `--refine-catalog`, a single `wiki-catalog` task runs first and the page tasks queue only once its refined outline validates.

Source: `rust/crates/cairn-query/src/{tasks/,tools_wiki.rs}`, `rust/crates/cairn-cli/src/cmds_knowledge/`, `docs/mcp-tools.md` (Wiki generation), `docs/flows/business-flows.md` (F5).

### 6.5 Three more paths that write to the bundle

```mermaid
flowchart TD
    subgraph review["cairn review — the PR review pack (review.rs)"]
        direction TB
        R1["compute the diff blast radius"] --> R2["enrich with review context<br/>matching memories · compass guides · wiki pages"]
        R2 --> R3["render — text, markdown or JSON"]
        R1 --> R4["--pre-submit memory guard<br/>blocking memories become findings, not a pass"]
        R5["--capture-event<br/>comment symbols resolved against the graph"] --> R3
    end

    subgraph skill["cairn skill generate (skillgen.rs)"]
        direction TB
        K1["resolve the selector"] --> K2["rank candidates by centrality"]
        K2 --> K3["assemble the draft"] --> K4["render SKILL.md"]
        K4 --> K5{"pre-write critic gate —<br/>does every reference resolve?"}
        K5 -- "yes" --> K6["written"]
        K5 -- "no" --> K7["rejected, naming the unresolved references"]
        K6 -.-> K8["polish stage — a skill-polish task in the queue"]
    end

    subgraph ingest["cairn knowledge ingest (ingest/)"]
        direction TB
        G1["load the ingest config"] --> G2["source adapters — parse each document"]
        G2 --> G3["classify · build a stable identity"]
        G3 --> G4["stage into the outbox<br/>staged rows · skipped rows · a manifest"]
        G4 --> G5["approved run — execute the manifest"]
        G5 --> G6["update the links of all entries<br/>and report dangling pointers"]
    end
```

Each ends in the same kind of check that guards the task queue: the skill in a pre-write critic gate, the ingest run in a link update plus a dangling-pointer report, the review in a memory guard that reports blocking past mistakes.

Source: `rust/crates/cairn-query/src/{review,skillgen,ingest}.rs` (module headers and public functions).

---

## 7. Operations

### 7.1 `cairn doctor` — the check catalog

Thirteen checks run in a fixed order (a fourteenth, `flow_skills`, is added only while a confirmed flow's skill is stale) against a read-only connection; each yields PASS, WARN or FAIL with a detail and a hint. The exit code is 0 unless any row is FAIL.

| # | Check | Inspects | Status rule |
|---|---|---|---|
| 1 | `schema` | `PRAGMA quick_check` | ok → PASS, anything else → FAIL |
| 2 | `embeddings` | the configured backend and the vectors of documents, knowledge and memories | vectors only for another model, the hash backend, or a native model not cached → WARN; stored code vectors are named as unused without changing the status |
| 3 | `embed_server` | `GET /models`, a parity sample of up to 16 stored knowledge and memory texts (mean cosine ≥ 0.98), a `POST /embeddings` ping | unreachable, model missing or POST failing → FAIL |
| 4 | `freshness` | repos stuck in `building`, last build older than 7 days | |
| 5 | `parse_errors` | the count and the 5 newest rows | |
| 6 | `edge_signals` | the three resolver signal columns; signal-less reference edges | |
| 7 | `concurrency` | `lock_contention` and `stray_swept` events over 7 days | |
| 8 | `tool_health` | per-tool error rate > 10 % or p95 > 5 s over 7 days (`tool_metrics`) | |
| 9 | `memory_staleness` | tribal memory files with no lookup in 30 days (`memory_refs`) | |
| 10 | `config` | 10 `CAIRN_*` knobs; the embedding and key ones with their source (env, file, default) | PASS only |
| 11 | `daemon` | remembered bind + `/healthz` | PASS both when absent and when serving |
| 12 | `environment` | agent-client registrations and hook configs | stale SSE / stdio registration or broken hooks → FAIL |
| 13 | `agent_files` | the workspace and global install manifests | older than the binary, from before manifests, or hand-edited → WARN |
| 14 | `flow_skills` | `cairn-flow-*` skills of confirmed flows (listed only when one is stale) | a flow that can no longer be re-derived → WARN |

A missing or unopenable store short-circuits to `schema` FAIL plus WARN rows for everything else. `--fix` rewrites stale **user-owned** registrations and hook configs (a `.bak` first; it refuses a file modified in the last 60 s and never touches workspace-owned configs), then re-runs the environment check. Doctor never spawns a process and never repairs the store itself.

Source: `rust/crates/cairn-cli/src/cmds_doctor.rs`, `rust/crates/cairn-cli/src/cmds_doctor/`.

### 7.2 Delivery pipeline — from edit to `main`

```mermaid
flowchart TD
    subgraph L0["Layer 0 · local — prek pre-commit"]
        direction TB
        A1["gitleaks · yaml / toml / merge-conflict / large-file hygiene"]
        A2["comment-style ratchet — cargo xtask comment-style"]
        A3["cargo fmt --check · cargo clippy -D warnings"]
    end

    PR["Push a feature branch · open a PR<br/>conventional title · audit checklist filled in"]

    subgraph L1["Layer 1 · CI on every PR"]
        direction TB
        B0["ci.yml · pr-title"]
        B1["ci.yml · pre-commit — prek run --all-files"]
        B2["ci.yml · quality-ratchet — comment-style · doc links · flow-coverage<br/>conformance-table · scip-fixture · skill-evals"]
        B3["ci.yml · dependency-review · container smoke"]
        B4["rust.yml · fmt · clippy · test · windows · cargo-deny"]
        B5["rust-parity.yml · xtask parity × 3 stores · cli-golden · G2 dump diff"]
    end

    subgraph L2["Layer 2 · review gate — human or agent"]
        direction TB
        C1["PR template checklist<br/>blast radius · layering · cairn update · record_memory · doctor · flows"]
        C2["review.yml · advisory cairn review --pre-submit comment"]
        C3["CODEOWNERS approval"]
    end

    A1 & A2 & A3 --> PR
    PR --> B0
    B0 & B1 & B2 & B3 & B4 & B5 --> C1
    C1 --> C2 --> C3
    C3 --> M["Merge to main — PR only, behind the required checks"]
    M --> P["After the task: cairn update · record_memory<br/>cairn doctor on performance or fallback paths"]
```

Never push to `main` directly (it skips the title, dependency-review and review gates), never `--no-verify` past a failed hook, and commit and PR titles must be conventional (`type(scope): subject`).

Source: `.pre-commit-config.yaml`, `.github/workflows/{ci,rust,rust-parity,review}.yml`, `.github/PULL_REQUEST_TEMPLATE.md`.

### 7.3 Release pipeline — tag-driven

```mermaid
flowchart TD
    C["CHANGELOG — hand-curated<br/>turn [Unreleased] into ## [X.Y.Z]"] --> B["cargo xtask bump<br/>SemVer from conventional commits<br/>feat = minor · fix / refactor / perf = patch<br/>! or BREAKING CHANGE = major"]
    B --> W["Writes Cargo.toml · Cargo.lock · pyproject.toml<br/>commits “bump: version A → B” · tags vX.Y.Z"]
    W --> P["Land the bump on main, then push the tag"]
    P --> R1["release.yml<br/>verify-tag → 7 maturin wheels → sdist<br/>→ publish-pypi (OIDC trusted publishing)<br/>→ github-release (notes cut from the CHANGELOG)"]
    P --> R2["release-rust.yml<br/>5 binary targets · musl static-link check<br/>→ cairn-cli-&lt;ver&gt;-&lt;target&gt;.tar.gz + .sha256"]
    P --> R3["extension-release.yml<br/>build + clean-machine verify → cairn-ext.vsix"]
    R2 & R3 --> REL[("GitHub Release")]
    R1 --> PYPI[("PyPI cairn-intel<br/>the wheel is the cairn binary")]
```

The bump never writes the CHANGELOG — the changelog is curated prose and stays hand-maintained.

Source: `rust/crates/xtask/src/bump.rs`, `.github/workflows/{release,release-rust,extension-release}.yml`, `docs/release-checklist.md`.

### 7.4 Install channels and `cairn upgrade`

| Channel | What gets installed | What `cairn upgrade` runs |
|---|---|---|
| `curl … install.sh` | release tarball + `.sha256` from GitHub Releases, verified → `~/.local/bin` (or `CAIRN_INSTALL_DIR`); writes `.cairn-install.json` | re-runs `install.sh --version L --install-dir D` |
| `install.sh --source` (default inside a checkout) | `cargo install --locked --path rust/crates/cairn-cli` | refuses — source and pinned installs are upgraded by hand |
| PyPI `cairn-intel` via pip / `uv tool` / `pipx` | a `py3-none-<platform>` wheel whose payload is the Rust binary (maturin `bindings = "bin"`, zero runtime deps) | `uv tool upgrade` · `pipx upgrade` · `pip install --upgrade` |
| `cargo binstall --git` / `cargo install --git` | the release tarballs / a source build | `cargo binstall … --force` / `cargo install … --force` |
| Container (`Dockerfile`) | cargo-chef release build → slim Debian runtime; `CAIRN_HOME=/data`, `cairn serve --host 0.0.0.0`, `/healthz` healthcheck | rebuild the image |

The channel is detected from files beside the running binary (`.cairn-install.json`, `uv-receipt.json`, `pipx_metadata.json`, `.crates.toml`), not from PATH lookup. If a daemon is live after an upgrade, `cairn serve restart` is needed because `cairn connect` only restarts it on the next dial.

Source: `scripts/install.sh`, `pyproject.toml`, `Dockerfile`, `rust/crates/cairn-cli/src/cmds_lifecycle/upgrade.rs` (`run_upgrade`, `detect_channel_at`).

### 7.5 Configuration and environment knobs

```mermaid
flowchart LR
    WS["cairn.json in the workspace<br/>exclude · include · include_nested_repos<br/>scip.indexes · generated · commands<br/>repo_namespaces"] --> BUILD["cairn-build"]
    CFG["~/.cairn/config.json<br/>embedding knobs, written by the dashboard"] --> SEARCH["search · cairn embed"]
    ENV["CAIRN_* environment<br/>wins over config.json"] --> SEARCH
    ENV --> ALL["every surface"]
```

| Knob | Default | Changes |
|---|---|---|
| `CAIRN_HOME` | `~/.cairn` | where stores, the registry and `config.json` live |
| `CAIRN_WORKSPACE` · `CAIRN_DB` · `CAIRN_KNOWLEDGE` | cwd-derived | which workspace and which store files to use |
| `CAIRN_READ_ONLY` | unset | open read-only, skip freshness refresh, refuse the dashboard settings save |
| `CAIRN_NO_REFRESH` | unset | `=1` skips the freshness repair before a CLI read |
| `CAIRN_WORKERS` | CPU count (clamped 1–256) | parse pool size |
| `CAIRN_EMBED_BACKEND` | `local` (hash) | the embedder for documents, knowledge and memories: `local`/`hash` · `server` · `omlx` · `ollama` · `native` |
| `CAIRN_EMBED_BASE_URL` · `CAIRN_EMBED_SERVER_MODEL` | preset per backend · `bge-m3` | the OpenAI-compatible embeddings server |
| `CAIRN_EMBED_API_KEY` · `CAIRN_EMBED_TIMEOUT` · `CAIRN_EMBED_SERVER_BATCH` | none · 30 s · 32 | server auth, timeout, batch size |
| `CAIRN_EMBED_ALLOW_REMOTE_HTTP` | unset | `=1` permits cleartext HTTP off loopback |
| `CAIRN_EMBED_MODEL_STAMP` | `server/<host>/<model>` | model stamp of new and searched vectors from the embeddings server |
| `CAIRN_SCIP_COMMANDS` | unset | non-empty lets `index`, `build` and `init` start SCIP indexers: the known ones and repo-committed `scip.commands` argv; unset, only existing index files are used |
| `CAIRN_DATAFLOW_MAX_SYMBOLS` | 2000 | cap on the precomputed impact index |
| `CAIRN_REPO_NAMESPACES` | `cairn.json`, then a default table | namespace map for cross-repo resolution on every path |
| `CAIRN_LLM_BACKEND` | unset | `droid`, `opencode` or `claude`: the agent CLI that `cairn memory capture` and `compass generate --use-llm` drive; any other value queues a task |
| `CAIRN_MCP_API_KEY` | none | bearer key; mandatory on non-loopback binds |
| `CAIRN_MAX_RESULT_CHARS` | 60 000 | cap on one MCP tool result |
| `CAIRN_TELEMETRY` | on | `off` stops local `tool_metrics` / `events` writes |
| `CAIRN_TOOL_METRICS_MAX_ROWS` · `CAIRN_TOOL_METRICS_MAX_AGE_SECONDS` | — | retention of the tool-health table |
| `CAIRN_BIN` | the running binary | the executable `cairn connect` starts the daemon from |
| `CAIRN_HOOK_CHILD` | unset | `1` on cairn children the hooks spawn; set, `hooks run` exits 0 without work |
| `HF_HOME` · `FASTEMBED_CACHE_DIR` | `<CAIRN_HOME>/fastembed-cache` | cache root of the native bge-m3 weights; `HF_HOME` wins over `FASTEMBED_CACHE_DIR` |

The README's environment table carries the same knobs with fuller effect text.
`CAIRN_RERANK`, `CAIRN_RERANK_MIN_MARGIN`, `CAIRN_FUSION`, `CAIRN_ANN_BACKEND`, `CAIRN_CHUNK_VARIANT` and a `rerank_enabled` file in `CAIRN_HOME` have no effect; they are ignored without an error.

Source: `README.md` (env table), `rust/crates/cairn-query/src/tools_search.rs`, `rust/crates/cairn-build/src/{builder,dataflow,embeddings,scip/indexers}.rs`, `rust/crates/cairn-cli/src/{cmds_core,cmds_knowledge}/`, `rust/crates/cairn-daemon/src/auth.rs`.

### 7.6 Tests, goldens and fixtures

```mermaid
flowchart LR
    subgraph integ["Integration tests — rust/crates/*/tests"]
        I1["cairn-parse<br/>parser_golden"]
        I2["cairn-build<br/>builder · resolver · closure<br/>incremental · scip · embeddings parity"]
        I3["cairn-query<br/>nav · flow · search · km goldens<br/>federation walk · wiki plan"]
        I4["cairn-daemon<br/>tool catalog · auth and lifecycle<br/>tool metrics"]
        I5["cairn-cli<br/>dashboard parity · impact guard<br/>update-file · hooks"]
        I6["cairn-store<br/>canonical dump golden"]
    end

    subgraph oracle["Replay oracles — cargo xtask, driven by rust-parity.yml"]
        O1["parity<br/>frozen MCP goldens over pinned stores"]
        O2["cli-golden<br/>CLI output over a seeded scratch store"]
        O3["G2<br/>build-graph → canonical dump → kg-diff"]
        O4["conformance-table · scip-fixture<br/>flow-coverage --check"]
    end

    FIX[("fixtures and goldens<br/>tests/fixtures/golden/<br/>tests/fixtures/scip-indexing/<br/>rust/golden/{mcp,nav,flow,km,search,cli,dump,embed,stores}")]
    U["unit tests<br/>#[cfg(test)] inside each module"]

    FIX --- I1 & I2 & I3 & I4 & I5 & I6
    FIX --- O1 & O2 & O3 & O4
    U --> CI1["rust.yml — fmt · clippy · test · windows · deny"]
    I1 & I2 & I3 & I4 & I5 & I6 --> CI1
    O1 & O2 & O3 --> CI2["rust-parity.yml — PR and daily<br/>weekly-smoke.yml — cli-smoke over a pinned corpus"]
    O4 --> CI3["ci.yml quality-ratchet — a stale table fails CI"]
```

The design principle behind this layout: **golden tests pin order-invariant facts**. A frozen MCP golden, a canonical store dump and a per-language `expected.json` each assert an output that does not depend on traversal order, parse-pool size or filesystem timing — which is what lets the Rust port be verified byte-for-byte against its predecessor and lets a release binary be replayed over the same fixtures in CI.

| Crate | Integration tests | What they guard |
|---|---|---|
| `cairn-parse` | `parser_golden` | per-language symbol / edge / import extraction against committed fixtures |
| `cairn-build` | `builder_parity` `resolver_semantics` `closure_semantics` `incremental_detect` `incremental_graft` `scip_import` `builder_scip_overlay` `embeddings_parity` | pool-size independence, resolver tiers and arity, closure distances, a grafted update equaling a full rebuild, SCIP overlay authority, a full build dropping code vectors and keeping the knowledge side |
| `cairn-query` | `nav_golden` `flow_golden` `golden_search` `km_golden` `federation_walk` `wiki_plan` `native_embed` | byte parity of the nav and flow tools, the plan-to-queue contract, the federation walk |
| `cairn-daemon` | `daemon_tools` `auth_lifecycle` `tool_metrics` | the 19-tool catalog, bearer and healthz matrix, keyless write refusals, metrics retention |
| `cairn-cli` | `dashboard_parity` `impact_guard` `update_file` `import_scip_output` `init_hooks` `cli_tool_metrics` `config_display` | route parity over a synthetic store, the impact collision guard, hook installation |
| `cairn-store` | `canonical_dump_golden` | byte equality of the canonical dump |

Source: `rust/crates/*/tests/`, `rust/crates/xtask/src/{parity,cli_golden,flow_coverage,conformance_table}.rs`, `scripts/g2_check.sh`, `.github/workflows/{rust,rust-parity,weekly-smoke}.yml`.

### 7.7 Module map — the layering the registry encodes

Every engine source file belongs to one owning module
([docs/modules/modules.json](modules/modules.json)). The arrows below are the
`may_import` edges the registry allows; baselined debt is the set of real
edges the code still has that these arrows do not.

```mermaid
flowchart TB
    CMDS["cli commands<br/>core · lifecycle · knowledge · daemon · dashboard · agents · doctor · pack"]
    APP["cli.app + cli.shared"]
    GATES["cli.gates"]
    DAEMON["cairn-daemon<br/>server · lifecycle · tools"]
    BUILD["cairn-build<br/>scan · graph · resolver · incremental · scip · derived · embed"]
    PARSE["cairn-parse<br/>per-language extraction"]
    QK["query knowledge<br/>km · entry_links · tasks · wiki · ingest · skillgen · review"]
    QG["query graph/nav<br/>graph · nav · flow · repo · federation · blast · search"]
    EMB["cairn-embed<br/>(future crate)"]
    UTIL["cairn-util / query.util<br/>json · text · http"]
    STORE["cairn-store<br/>core · schema · swap · dump"]

    CMDS --> APP
    CMDS --> BUILD
    CMDS --> QK
    CMDS --> DAEMON
    GATES --> BUILD
    DAEMON --> QK
    DAEMON --> STORE
    APP --> STORE
    BUILD --> PARSE
    QK --> QG
    QK --> EMB
    BUILD --> EMB
    BUILD --> STORE
    QG --> EMB
    QG --> STORE
    EMB --> UTIL
    QG --> UTIL
    BUILD --> UTIL
```

Commands are leaves: only `cli.app` imports them, and they import only
`cli.shared` and the engine crates. `query.graph` is the base of the query
crate — navigation, flow, repo, federation, blast and search point at it,
never the reverse. Each table has exactly one writing module, and
`cairn-util` plus `cairn-embed` (future crates) take the shared-helper and
embedding layers out of `cairn-build` and `cairn-query`, removing the
inverted build-to-query dependency.

Source: `docs/modules/modules.json`, `docs/modules/index.md`.

### 7.8 Module drift gate — how a change meets the registry

```mermaid
flowchart LR
    REG["docs/modules/modules.json<br/>54 modules · may_import · writers"]
    BASE["docs/modules/baseline.json<br/>illegal imports · oversize · extra writers"]
    SRC["engine src tree<br/>rust/crates/*/src"]

    X["cargo xtask module-map<br/>tree-sitter extraction"]
    REG --> X
    BASE --> X
    SRC --> X

    X --> MAP["docs/modules/module-map.md<br/>regenerated"]
    X --> CI{"--check"}
    CI -- "orphan · new debt · stale debt · cycle · stale map" --> FAIL["CI fails"]
    CI -- "clean" --> OK["CI passes"]
    UPD["--update-baseline<br/>shrink only"] --> BASE
    INIT["--init<br/>seed once"] --> BASE
    X --> UPD
    X --> INIT
```

The gate runs in the `quality-ratchet` CI job next to the other freshness
gates. The baseline is the split backlog: each follow-up refactor phase ends
with a smaller baseline, and `--update-baseline` refuses to write one entry
the tree does not justify.

Source: `rust/crates/xtask/src/{module_map,rust_extract}.rs`, `.github/workflows/ci.yml` (quality-ratchet), `docs/modules/baseline.json`, `Makefile`.
