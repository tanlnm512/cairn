tools: Read, Grep, Glob, SubagentHandback
digest: lens ux · BLOCK 0 · WARN 0 · NIT 0

The ux lens found nothing to file on attempt 2.

Prior findings:
- **Round-1 finding ux-02 is fixed.** Line 3 of `/Users/lnmtan/Projects/others/cairn/.github/smoke/cli-commands.txt` is now `cairn search URL* --mode keyword --scope code --kind class --json`. It no longer uses `--no-refresh`, which `SearchArgs` dropped, and it pairs `--kind` with `--scope code`, which `request.rs` requires. In keyword mode the route cache is never consulted (`cache.rs:31`, `request.mode.uses_vectors()`), so the cached-answer path cannot affect this line.
- **Round-1 finding ux-01 is not re-filed.** You told me it was ruled acceptable. ux.md's States table still fixes the CLI Empty copy at exactly `No results for 'QUERY'.` and the MCP copy at `No results for 'QUERY' (scope SCOPE, mode MODE). Try scope all or mode keyword.`, and `render.rs:39-48` prints exactly those strings.

The four checks you asked for:
1. **Third `--all-stores` failure copy.** ux.md says `REGISTRY_PATH is not a parseable workspace registry (DETAIL)` (with `--all-stores`, exit 1). The code matches:
   - `cairn-store/src/paths.rs:107-112` builds `"{} is not a parseable workspace registry ({e})"` from `path.display()`.
   - `try_registered_stores` passes it through `search.rs:282` as `SearchError::Failed`.
   - The CLI's `command_error` prints it as `Error: …` and returns `ExitCode::FAILURE`, which is exit 1, with no JSON document.
   - Over MCP, `tools.rs:1010` returns the same message as an error result.
   - `tests/search_stores.rs:258-272` checks the prefix, the closing `)`, exit 1 and an empty stdout.
   - The first two messages, `No stores are registered.` and `No store could be searched.`, still match.
2. **CHANGELOG.md `[Unreleased]`.** Every claim I checked against the code holds:
   - the `--limit` and `--threshold` ranges and defaults, enforced by clap's range and `parse_threshold`;
   - which options apply only with `--scope code` and which only with `--scope memory`;
   - `--no-cache`;
   - the six removed subcommands are gone from the CLI;
   - the tool count of 19;
   - `record_memory type=path` accepts `tool=search` or `explore`, and old paths saved as `semantic_search` still answer through `LEGACY_SEARCH_TOOL` in `path_cache.rs:31-32`;
   - the three `--all-stores` exit-1 messages;
   - a store that cannot be searched shows up as a note and in the `errors` map.
3. **docs/cli-reference.md.** The `### cairn search` options table matches `SearchArgs` in `args.rs:230-279`. Its route-cache conditions match `cache.rs:30-34`, the cap of 5 callers and callees matches `NEIGHBOR_CAP = 5`, and the exit codes match `cmds_core/search.rs`. The same three `--all-stores` messages are listed. The file has no remaining references to the removed commands or tools.
4. **JSON `backend` field.** It now holds the configured backend name, as ux.md says: both `search.rs:312` and `stores.rs:53` set `request.mode.uses_vectors().then(backend_name)`, so it is `null` in keyword mode. The fallback note and the semantic-failure error still name the backend actually used, through `backend_label` (`search.rs:465-471`). ux.md does not say which backend those two must name, so that is not a finding.

One edge case below the bar, not filed: if `workspaces.json` exists but cannot be read (for example, permission denied), `try_load_registry` (`paths.rs:94`) prints `Error: PATH: <io error>` and exits 1. That wording is not one of ux.md's three messages, but it still names the file, and the function was not changed in this diff.

Files read:
- /Users/lnmtan/Projects/others/cairn/.github/smoke/cli-commands.txt
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/stores.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/render.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/cache.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-store/src/paths.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-cli/src/cmds_core/search.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-cli/src/cmds_core/args.rs
- /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-cli/tests/search_stores.rs
- /Users/lnmtan/Projects/others/cairn/specs/unified-search/runs/review/diff.patch (the CHANGELOG.md and docs/cli-reference.md hunks)
