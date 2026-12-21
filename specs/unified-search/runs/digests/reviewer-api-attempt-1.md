tools: Read, Grep, Glob, SubagentHandback
digest: lens api · BLOCK 0 · WARN 3 · NIT 0
F-api-01 · WARN · rust/crates/cairn-query/src/search.rs:306 · API-05 · With `--scope code` (MCP `scope=code`), a route-cache answer returns the cached symbols without applying `--kind`/`kind`, so a search filtered by kind can return symbols of other kinds, which breaks FR-011 and FR-012's rule that a value is "never clamped or ignored".
F-api-02 · WARN · rust/crates/cairn-query/src/search.rs:452 · API-05 · The JSON `backend` field holds the effective embedder (`hash`/`native`), but ux.md pins it as "the configured backend name", so the default `local` config reports `hash`, while the `semantic_backend` telemetry event for the same search records `local`.
F-api-03 · WARN · CHANGELOG.md:14 · API-06 · The diff removes six released CLI commands and eight released MCP tools and reshapes `cairn search`, but leaves CHANGELOG.md's `[Unreleased]` section empty, which skips the repo's required record of a change to the shape of the public CLI or MCP surface.

## Evidence

### F-api-01
Spec FR-011 (spec.md:221-225): "`--kind KIND` shall keep only code hits of that symbol kind; both are accepted only with `--scope code`". FR-012 (spec.md:240-241): "it is never clamped or ignored."

The cache branch returns before any layer ranking runs (rust/crates/cairn-query/src/search.rs:306-312):
```
    if request.scope == Scope::Code
        && let Some(answer) = consult_cache()
    {
        let hits = cache::hits(conn, &answer, request.limit)
            .into_iter()
            .map(|hit| with_neighbors(conn, request, hit))
            .collect();
```
The cache check ignores `kind` (rust/crates/cairn-query/src/search/cache.rs:30-34):
```
    let consulted = request.cache
        && request.mode.uses_vectors()
        && !request.all_stores
        && matches!(request.scope, Scope::Code | Scope::All)
        && bundle.root.is_dir();
```
`cache::hits` maps every cached `SymbolRow` to a hit with no kind check (cache.rs:48-78). The only kind filter sits in the layer pass that this branch skips (rust/crates/cairn-query/src/search/code.rs:41, 43, 77):
```
    let kind = ctx.request.kind.as_deref();
        match keyword_symbols(ctx.conn, &ctx.request.query, kind, ctx.pool as i64) {
                .filter(|m| kind.is_none_or(|k| m.kind == k))
```
Trigger: `cairn search --scope code --kind class "Q"` (default hybrid mode, cache on) when an accepted path matches Q. The cached functions or methods come back as the answer. No test in rust/crates/cairn-cli/tests/search_cache.rs uses `kind`.

### F-api-02
ux.md:86-87: "`query` (string), `scope`, `mode`, `backend` (the configured backend name, `null` in keyword mode)".

rust/crates/cairn-query/src/search.rs:450-458:
```
/// The backend a note or the JSON `backend` names: the effective embedder
/// when it runs locally, else the configured name.
fn backend_label(env: &SemanticEnv) -> String {
    match env.backend {
        EffectiveBackend::Hash => "hash".to_string(),
        EffectiveBackend::Native => "native".to_string(),
        EffectiveBackend::Server | EffectiveBackend::Unavailable => backend_name(),
    }
}
```
The configured name defaults to `local`, which resolves to Hash (rust/crates/cairn-embed/src/lib.rs:67-69 `config_value("CAIRN_EMBED_BACKEND").unwrap_or_else(|| "local".to_string())` and :202 `"hash" | "local" => (EffectiveBackend::Hash, None),`). So with the default config the JSON says `"backend": "hash"`. Meanwhile the MCP telemetry for the same search records the configured name (rust/crates/cairn-daemon/src/tools.rs:176 `let attrs = serde_json::json!({ "backend": tools_search::backend_name() }).to_string();`). The same value is also used in rust/crates/cairn-query/src/search/stores.rs:53 `let backend = request.mode.uses_vectors().then(|| backend_label(env));`.

### F-api-03
These released surfaces are removed (sanctioned by FR-014 as a clean break, with no alias and no runtime notice):
```
-    #[command(name = "federated-search")]
-    FederatedSearch(FederatedSearchArgs),
-    Semantic(SemanticArgs),
-    Ask(AskArgs),
```
(rust/crates/cairn-cli/src/cmds_core/args.rs, diff side `-`). The MCP catalog drops `"search_symbols"`, `"semantic_search"`, `"recall_memory"`, `"knowledge_search"`, `"search_knowledge"`, `"ask_compass"`, `"federated_search"` and `"wiki_search"` (rust/crates/cairn-daemon/src/tools.rs, diff side `-`). `cairn search` changes from `pattern` plus `--refresh/--no-refresh` with a JSON row array to the FR-001 shape.

How the repo records a break:
- .github/PULL_REQUEST_TEMPLATE.md:30 `- [ ] **CHANGELOG** — \`[Unreleased]\` entry added (feature/bugfix only)`
- docs/release-checklist.md:63-65 `- [ ] Public CLI flags / MCP tool signatures haven't changed shape, or the change is documented in CHANGELOG.md.` / `- [ ] \`[Unreleased]\` in CHANGELOG.md reflects what shipped.`
- Precedent: the earlier spec-factory feature has its CHANGELOG entry tagged with its spec name (CHANGELOG.md:59 `... pages imported as written. (document-wiki)`).

Current state: CHANGELOG.md:14-16 holds `## [Unreleased]`, a blank line, then `## [0.26.1] - 2026-12-15`, so no entry exists. CHANGELOG.md is not in runs/review/paths.txt. The contract leaves room for this record: FR-015 exempts `CHANGELOG.md` from the removed-name scan (spec.md:287). FR-014's "no upgrade notice" covers aliases and runtime notices, not the changelog record of the removal.

## Checked and clean
- The MCP `search` schema has the 12 FR-012 parameters in order, with the CLI defaults and limits (`DEFAULT_LIMIT`, `MAX_LIMIT`, `DEFAULT_THRESHOLD`).
- Strict MCP parsing errors name the parameter.
- `tools/list` order matches FR-014's 19 names.
- Exit codes: 0 with hits, 1 for no hit, missing store, semantic failure or the all-stores failures, and 2 for usage errors.
- The JSON key order and per-layer keys match ux.md.
- The `record_memory tool=search` error copy matches FR-013.
- The `cairn metrics` quality keys follow NFR-004.
- The cairn-query renames and removals are listed in tech.md Interfaces or belong to the removed tools.
