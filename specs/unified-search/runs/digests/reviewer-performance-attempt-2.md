tools: Read, Grep, Glob
digest: lens performance · BLOCK 0 · WARN 0 · NIT 0

I found nothing to flag in this round's changes. I did not re-file F-performance-01 (the repeat memory scan in rust/crates/cairn-query/src/search/votes.rs). This round did not touch votes.rs, and it did not change when votes are counted (search.rs:410-416), so that cost is the same as in round 1.

What I checked, with nothing to flag:

- **Cache kind filter** (/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/cache.rs, `hits`): `.filter(|row| kind.is_none_or(|wanted| row.kind == wanted)).take(limit)` makes one pass over the cached path's symbols. It does one `code::finish` call per hit kept, so the work stops at `request.limit`.

- **Fall-through to full ranking** (/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search.rs:316-337, 363-367): when the filter leaves nothing, the search falls through to full ranking. That path costs the same as an ordinary cache miss: one cache lookup, then one normal ranking. The cache is still consulted at most once per search. Scope `code` checks it only in the early branch, and scope `all` checks it only at line 364. No hits come back from the cache on that path, so no neighbour lookups run before the fall-through.

- **Registry loading** (/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_federation.rs `try_registered_stores`, search.rs:282): `workspaces.json` is read once per `--all-stores` call through `cairn_store::paths::try_load_registry()`, and the mapping is a single pass. /Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/search/stores.rs opens each registered store once, read-only, and runs one code gather per store. That is what the contract asks for, and nothing reads the registry again inside a loop.

- **Path cache** (/Users/lnmtan/Projects/others/cairn/rust/crates/cairn-query/src/tools_flow/path_cache.rs `lookup_cached_answer`): the change adds a `HashSet` pass that removes duplicate symbols from the cached path. Its cost grows only with the number of symbols in that one path.

I did not measure anything myself. Your 9.84 ms release p95 against the 50 ms bound is consistent with this reading.
