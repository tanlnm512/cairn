tools: Read, Grep, Glob, SubagentHandback
digest: lens ux · BLOCK 0 · WARN 2 · NIT 0
F-ux-01 · WARN · rust/crates/cairn-query/src/search/render.rs:14 · UX-04 · When a search ends with no hits, every note is dropped from the CLI text and the MCP result, so the user sees a plain "No results" and never learns why: a missing or mistyped knowledge bundle, a store that could not be searched, or a vector ranking that fell back to keyword. Over MCP the agent is also told to "Try scope all or mode keyword", which does not address the real cause.
F-ux-02 · WARN · .github/smoke/cli-commands.txt:3 · UX-06 · The committed weekly-smoke command `cairn search URL* --kind class --no-refresh --json` now exits 2 in two ways (`--no-refresh` was removed, and `--kind` without `--scope code` is refused), so the scheduled CLI smoke replay fails on its third command.

## Evidence

### F-ux-01
Each layer that cannot be searched is recorded only as a note (rust/crates/cairn-query/src/search.rs:370-380, 344):
```
if !searchable(layer) {
    gathered.layer_unavailable(
        layer.as_str(),
        &format!("no knowledge bundle at {}", bundle.root.display()),
    );
...
Err(reason) => notes.push(fallback_note(backend, &reason)),
```
So `--scope docs` or `--scope memory` with no bundle (or a wrong `--knowledge PATH`) gives `hits = []` and a note naming the missing bundle. The renderer then throws that note away (render.rs:13-15, 39-48):
```
pub fn render_text(response: &SearchResponse, surface: Surface) -> String {
    if response.hits.is_empty() {
        return empty_text(response, surface);
...
pub fn empty_text(response: &SearchResponse, surface: Surface) -> String {
    match surface {
        Surface::Cli => format!("No results for '{}'.", response.query),
        Surface::Mcp => format!(
            "No results for '{}' (scope {}, mode {}). Try scope all or mode keyword.",
```
The CLI does the same (rust/crates/cairn-cli/src/cmds_core/search.rs:81-83):
```
if response.hits.is_empty() {
    eprintln!("{}", core::empty_text(&response, Surface::Cli));
    return negative_answer();
```
The MCP handler returns `render_text` unchanged (rust/crates/cairn-daemon/src/tools.rs:1011, 1034). The same loss hits `--all-stores` when the stores that were searched return nothing: the "store WORKSPACE not searched: REASON." notes never reach text output. Only `--json` keeps `notes`.
The contract this breaks: spec.md NFR-002, "a layer or store that cannot be searched … shall be named in a note while the other layers still answer". ux.md defines the copy for those notes: "unavailable layer — `LAYER layer unavailable: REASON.`" and "store WORKSPACE_PATH not searched: REASON." On the text surfaces those notes can never appear when nothing was found.

### F-ux-02
.github/smoke/cli-commands.txt:3:
```
cairn search URL* --kind class --no-refresh --json
```
The new `SearchArgs` (rust/crates/cairn-cli/src/cmds_core/args.rs:229-279) has no `--no-refresh`; the diff removed it (diff lines 3610-3615, `-    #[arg(long = "no-refresh")]`). Clap rejects the unknown flag with exit 2. Even without it, request.rs:199-215 refuses `--kind` under the default scope `all` with "--kind applies to --scope code only" (exit 2). The replay treats any nonzero exit as a failure (rust/crates/xtask/src/cli_smoke.rs:137-150, `println!("::error::smoke command failed (exit {code}): {command}"); … return Ok(1);`). .github/workflows/weekly-smoke.yml:50-51 runs `cargo xtask cli-smoke .github/smoke/cli-commands.txt`.
This file is not in paths.txt, but the diff is what breaks it. spec.md A13 drops `--refresh`/`--no-refresh` "invalidated if a template or user workflow depends on them", and this committed workflow does.

Checked and clean:
- Help strings and examples (help.rs).
- Clap and validator error copy against ux.md, CLI and MCP spellings.
- Exit codes 0/1/2, and JSON printed with no hits but not on errors.
- Header, hit block, `Cached:` line and JSON key order.
- The MCP `search` description and parameter order (FR-012).
- The routing instructions in server.rs.
- Removed commands and tools: clap refuses them; the MCP side returns `Unknown tool: NAME`.
- Hook, doctor and workflow hints, which now point at `cairn search`.
- docs/cli-reference.md `### cairn search` and docs/mcp-tools.md `## Search` against ux.md and FR-001/FR-012.

Files cited:
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/render.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-cli/src/cmds_core/search.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-daemon/src/tools.rs
- /Users/lnmtan/Projects/others/cairn/.github/smoke/cli-commands.txt
- /Users/lnmtan/Projects/others/cairn/rust/crates/xtask/src/cli_smoke.rs
