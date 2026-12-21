# Tests: unified-search

**Spec**: [spec.md](spec.md)
<!-- Black-box contract authored from spec.md and ux.md alone, blind to
     tech.md and tasks.md. Every automated Proof runs, from the repo root,
     one named integration test or one existing gate; the filter is exact,
     so each test must exist under exactly the name its Proof gives (a
     filter that matches no test exits 0 and proves nothing).
     New test files: cairn-cli holds search_cli, search_ranking,
     search_cache, search_memory, search_stores, search_surfaces and
     search_removal; cairn-daemon holds search_mcp; xtask holds
     search_bench. The CLI harness pins the hash embedding backend; a
     proof that runs in-process pins it on its own command line. Where a
     case needs controlled vectors or a recording backend, the test starts
     a loopback stand-in for the embedding server, as the existing build
     and document tests do: never a live server, a real home directory or
     the network. Scores quoted below are the 4-decimal figures the output
     prints. -->

## Test cases

### TC-001 — A plain search spans every layer in hybrid mode and exits 0
- **Proves**: FR-001
- **Given** a workspace whose store holds a function, an imported document passage, a knowledge document, a generated wiki page and a tribal memory, all holding the word `ledger` **When** the user runs `cairn search "ledger"` with no option **Then** stdout opens with the header `=== search: "ledger" (scope all, mode hybrid, N hit(s)) ===`, N matching the number of hit blocks, the hits include at least one `[code]`, one `[docs]` and one `[memory]` hit, and the command exits 0
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact plain_search_spans_every_layer_in_hybrid_mode`

### TC-002 — The limit defaults to 20 and holds at 1 and at 1000 on a large corpus
- **Proves**: FR-001
- **Given** a store holding 1,100 functions whose names all contain the word `widget` **When** the user searches for `widget` in keyword mode over code with no limit, with `--limit 1` and with `--limit 1000` **Then** exactly 20, 1 and 1000 hits print, the header counting each, and every run exits 0
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact limit_defaults_to_twenty_and_holds_at_one_and_one_thousand`

### TC-003 — A malformed or out-of-range value exits 2 naming the flag
- **Proves**: FR-001
- **Given** an indexed workspace **When** the user searches, once in text mode and once with `--json`, with an empty query, a query of spaces only, `--mode fuzzy`, `--scope web`, `--limit 0`, `--limit 1001`, `--limit ten`, `--threshold -0.1`, `--threshold 1.5`, `--threshold NaN` and `--threshold inf` **Then** each exits 2 with an error on stderr that names the flag and its allowed values or range — `query must not be empty` for the two queries — and prints nothing on stdout, no JSON document included; while `--threshold 0` and `--threshold 1` are accepted and never exit 2
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact malformed_values_exit_two_naming_the_flag`

### TC-004 — Only the listed options are accepted
- **Proves**: FR-001
- **Given** an indexed workspace **When** the user searches with `--refresh`, `--no-refresh`, `--compact`, `--rerank` and `--all-repos`, and then with every listed option in a valid combination **Then** each of the first five exits 2 as an unknown option and runs no search, and the valid combinations run and never exit 2
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact only_the_listed_options_are_accepted`

### TC-005 — A search with no hits says so and exits 1, in text and JSON
- **Proves**: FR-001
- **Given** an indexed workspace **When** the user searches for a word nothing in it holds, then again with `--json` **Then** the text run prints nothing on stdout, prints exactly `No results for 'QUERY'.` on stderr with the query in place of QUERY, and exits 1; the JSON run prints on stdout one JSON document whose `hits` list is empty, the same line on stderr, and exits 1
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact no_hit_search_says_so_and_exits_one_in_text_and_json`

### TC-006 — A missing store exits 1 and creates nothing
- **Proves**: FR-001
- **Given** a workspace that was never indexed, and a `--db` location where no store exists **When** the user searches in each **Then** each exits 1 with the same missing-store message every other read command prints, and afterwards no store exists at either location
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact missing_store_exits_one_and_creates_nothing`

### TC-007 — `--db` and `--knowledge` choose the store and bundle searched
- **Proves**: FR-001
- **Given** two indexed workspaces, each with its own store, knowledge bundle and a word only its own code, documents and memories hold **When** the user, inside the first, searches for the second's word with `--db` and `--knowledge` naming the second's store and bundle **Then** every hit comes from the second workspace's code, documents and memories, and searching the first's word the same way returns no hit
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact db_and_knowledge_choose_the_store_and_bundle_searched`

### TC-008 — Keyword mode ranks by keyword alone, honours wildcards and ignores the threshold
- **Proves**: FR-002
- **Given** an embedding stand-in, and functions named `parse_order`, `parse_invoice` and `render_order`, plus a function sharing no word with `parse` whose vector the stand-in places next to the query's **When** the user searches for `parse_*` in keyword mode over code, then again with `--threshold 1.0` **Then** both runs list exactly `parse_order` and `parse_invoice`, each found `via keyword` alone, the vector-near function absent, the two outputs identical, and the JSON `backend` is `null`
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact keyword_mode_ranks_by_keyword_alone_and_ignores_the_threshold`

### TC-009 — Semantic mode ranks by vectors alone and drops entries below the threshold
- **Proves**: FR-002
- **Given** an embedding stand-in that gives the query `refund money` a cosine similarity of 0.9 with function A, 0.25 with function B, and 0.0 with function C, whose name holds both query words **When** the user searches for it in semantic mode over code with the default threshold, then with `--threshold 0.2` **Then** the first run lists A alone, `via vector`, and the second A then B; C, though it shares the query's words, appears in neither
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact semantic_mode_ranks_by_vectors_alone_and_applies_the_threshold`

### TC-010 — Hybrid mode fuses the keyword and vector rankings by reciprocal rank with k = 60
- **Proves**: FR-002
- **Given** an embedding stand-in and three functions: X first by keyword and second by vector, Y first by vector and holding no query word, Z second by keyword and below the threshold by vector **When** the user searches over code in the default mode **Then** the order is X, Y, Z with scores `0.0325`, `0.0164` and `0.0161`, found `via keyword+vector`, `via vector` and `via keyword` respectively
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact hybrid_mode_fuses_keyword_and_vector_rankings_with_k_sixty`

### TC-011 — A limit above 50 widens each ranking's contribution
- **Proves**: FR-002
- **Given** a store holding 120 functions whose names all contain the word `widget` **When** the user searches for `widget` over code with `--limit 100` in keyword mode and in hybrid mode **Then** each run lists 100 hits, more than the 50 every ranking contributes at a smaller limit
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact a_limit_above_fifty_widens_each_ranking`

### TC-012 — Memories keep their own similarity cutoff whatever the threshold
- **Proves**: FR-002
- **Given** an embedding stand-in giving a query a similarity of 0.2 with memory M and with function F, and 0.05 with memory N **When** the user searches in semantic mode over every layer with `--threshold 0.5`, then with `--threshold 0` **Then** the first lists M and neither F nor N; the second lists M and F and still not N
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact memories_keep_their_own_cutoff_whatever_the_threshold`

### TC-013 — Each scope searches its layers and no other
- **Proves**: FR-003
- **Given** a store holding a function, an imported document passage, a knowledge document, a generated wiki page, a compass guide and a memory, all holding the word `ledger` **When** the user searches for `ledger` with each scope **Then** scope `code` lists the function alone; scope `docs` lists the passage, the knowledge document, the wiki page and the compass guide and nothing else; scope `memory` lists the memory alone; and scope `all` lists all six
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact each_scope_searches_its_layers_and_no_other`

### TC-014 — Generated pages are found by keyword ranking and skipped in semantic mode with a note
- **Proves**: FR-003
- **Given** a generated wiki page whose text holds `ledger` and `reconciliation` apart, so the query `reconciliation ledger` occurs nowhere in it as written **When** the user searches for that query over docs in hybrid and in keyword mode, in semantic mode over docs and over every layer, and in semantic mode over code **Then** the hybrid and keyword runs list the page `via keyword`; both semantic runs that include docs omit it and print `Note: generated pages have no vectors and were not searched in semantic mode.`; the semantic run over code prints no such note
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact generated_pages_rank_by_keyword_and_are_skipped_in_semantic_mode`

### TC-015 — Hybrid mode answers from keyword rankings when the query cannot be embedded
- **Proves**: FR-004
- **Given** a workspace whose configured embedding server address nothing listens on, and holding words a query matches **When** the user searches in the default mode, in text and with `--json` **Then** each exits 0 with hits found `via keyword` alone, and the text prints `Note: vector ranking unavailable (backend BACKEND: REASON); results are keyword only.` naming the server backend and the failure, the JSON `notes` list holding the same text without the `Note: ` prefix
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact hybrid_falls_back_to_keyword_when_the_query_cannot_be_embedded`

### TC-016 — Semantic mode fails when the query cannot be embedded, on both surfaces
- **Proves**: FR-004
- **Given** a workspace whose configured embedding server address nothing listens on, and a second workspace whose vectors were made under a model other than the one now configured **When** the user searches each in semantic mode, and an agent calls MCP `search` on each with mode `semantic`, and the user searches the second in the default mode **Then** each semantic search prints no hit: the CLI exits 1 with `Error: semantic mode needs query vectors: backend BACKEND: REASON; use --mode hybrid or keyword, or run cairn doctor` naming the backend and reason, and MCP returns an error result with the same text; the default-mode search on the second answers keyword-only with the fallback note
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact semantic_mode_fails_when_the_query_cannot_be_embedded`

### TC-017 — Results from the hash embedder say its vectors reflect token overlap only
- **Proves**: FR-004
- **Given** a workspace on the hash embedder **When** the user searches the same query in semantic, hybrid and keyword mode, with and without `--json` **Then** the semantic and hybrid runs print `Note: the hash embedder's vectors reflect token overlap only; configure an embedding backend for meaning search (see cairn doctor).` and report `backend` `hash`; the keyword run prints no such note and reports `backend` `null`
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact hash_backend_results_carry_the_token_overlap_note`

### TC-018 — Hits from every layer form one list ordered by fused score, capped by the limit
- **Proves**: FR-005
- **Given** an embedding stand-in and a store where a passage is first by both of its layer's rankings, a function first by keyword and second by vector, and a memory first by vector alone **When** the user searches every layer with `--json`, then with `--limit 2` **Then** the first run returns one `hits` list ranked 1 to N with scores never rising, the passage before the function before the memory; the second returns exactly two hits in total, the passage and the function
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact hits_from_every_layer_form_one_list_capped_by_the_limit`

### TC-019 — Ties break by id in ascending byte order
- **Proves**: FR-005
- **Given** a store where a function, a memory and an imported document passage each match a query and are each the only match in their own layer, so that their fused scores are equal **When** the user searches every layer in keyword mode, five times **Then** every run lists the three tied hits in ascending byte order of their ids — the `doc:` passage, then the `mem:` memory, then the `sym:` function
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact ties_break_by_id_in_ascending_byte_order`

### TC-020 — The same search gives the same list on every run
- **Proves**: FR-005
- **Given** an indexed workspace holding code, documents and memories **When** the user runs the same search five times in each mode, in text and with `--json` **Then** the five outputs of each are byte for byte identical
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact the_same_search_gives_the_same_list_on_every_run`

### TC-021 — Every hit names its layer and carries a prefixed id
- **Proves**: FR-006
- **Given** a store holding a function, an imported document passage, a knowledge document, a generated page and a memory that all match a query **When** the user searches every layer in text and with `--json` **Then** each hit's first line reads `RANK. [LAYER] TITLE  LOCATION` with LAYER `code`, `docs` or `memory`, and its second `   id ID · score SCORE · via LISTS` with a 4-decimal score; the function's id starts `sym:`, the passage's is `doc:` with its page id, `#` and its passage index, the generated page's starts `wiki:`, the knowledge document's `know:` and the memory's `mem:`; and the JSON hits carry the same layers and ids
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact every_hit_names_its_layer_and_a_prefixed_id`

### TC-022 — An unchanged item keeps its id across runs and re-indexing
- **Proves**: FR-006
- **Given** a workspace searched once, its hits' ids noted **When** an unrelated function is added and the code re-indexed, another document imported and another memory recorded, and the same search run again **Then** every item found before carries the identical id it had
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact an_unchanged_item_keeps_its_id_across_runs_and_reindexing`

### TC-023 — A passage hit names the page and heading path that `wiki_read` opens
- **Proves**: FR-006
- **Given** an imported document with a nested section holding a query word, its text longer than 200 characters **When** the user searches for the word, and an agent passes the hit's page id and heading path to MCP `wiki_read` **Then** the hit reads `[docs] DOCUMENT TITLE › HEADING PATH  page PAGE_ID` with an excerpt line of at most 200 characters on one line; its JSON carries `source` `passage`, `page_id` and `heading_path`; and `wiki_read` returns that section's text
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact passage_hit_names_the_page_and_heading_path_wiki_read_opens`

### TC-024 — A memory hit shows its tier, stance, references and marks as recall did
- **Proves**: FR-006
- **Given** a tribal memory with a preferred stance whose references all resolve, a tentative memory with one of two references gone, a memory with no stance and a stale memory **When** the user searches over memory, also with `--include-superseded` after one is revised **Then** each memory hit's location shows its tier, its refs-verified fraction and, when it has one, its stance, followed by ` [SUPERSEDED]` or ` [STALE]` where they apply, as memory recall printed them at Baseline; and its JSON carries `tier`, `stance`, `refs_verified` and `superseded`
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact memory_hit_shows_tier_stance_references_and_marks`

### TC-025 — The JSON document holds the documented keys in order and nothing else is on stdout
- **Proves**: FR-006
- **Given** a store holding every kind of item that matches a query **When** the user searches with `--json` over every layer, over code with `--include-callers`, and over code with `--all-stores` **Then** stdout parses as one JSON object whose keys are, in order, `query`, `scope`, `mode`, `backend`, `cached`, `hits`, `notes`, with `errors` added last only with `--all-stores`; each hit's keys open `rank`, `layer`, `id`, `title`, `location`, `score`, `via`, `boosted_by`, `excerpt` and go on with its layer's keys, `callers` and `callees` with `--include-callers` and `workspace` with `--all-stores`
- **Proof**: `cargo test -p cairn-cli --test search_ranking -- --exact json_document_holds_the_documented_keys_in_order`

### TC-026 — Over code, an accepted path is the answer
- **Proves**: FR-007
- **Given** an accepted path recorded for the intent `checkout flow` naming two functions that still exist **When** the user searches `checkout flow` over code, twice **Then** the line after the header is the route cache's `Cached:` line naming the path and ending `; --no-cache searches afresh`; the hits are exactly the two functions, `via cache`; the JSON `cached` object carries `tool`, `intent`, `match`, `confirmed`, `reused` and `since`; and the second run's `reused` is one more than the first's
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact over_code_an_accepted_path_is_the_answer`

### TC-027 — Over every layer, cached symbols are pinned first and every layer is still searched
- **Proves**: FR-007
- **Given** the same accepted path, and a document and a memory that also match the query, as one of the path's functions does by keyword **When** the user searches every layer **Then** the `Cached:` line follows the header, the two cached functions take ranks 1 and 2 `via cache`, the document and memory hits follow, and neither cached function appears again lower in the list
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact over_every_layer_cached_symbols_are_pinned_first`

### TC-028 — `--no-cache` and `cache=false` search afresh
- **Proves**: FR-007
- **Given** the same accepted path **When** the user searches with `--no-cache`, an agent calls MCP `search` with `cache` false, and an agent calls it with no `cache` argument **Then** the first two print no `Cached:` line, list no hit `via cache`, report `cached` as `null` and leave the reuse count as it was; the third prints the `Cached:` line ending `; cache=false searches afresh`
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact no_cache_and_cache_false_search_afresh`

### TC-029 — Keyword mode, docs and memory scopes and `--all-stores` never consult the cache
- **Proves**: FR-007
- **Given** the same accepted path in a registered workspace **When** the user searches its intent in keyword mode, over docs, over memory, and with `--all-stores --scope code` **Then** none prints a `Cached:` line or lists a hit `via cache`, and the path's reuse count is unchanged
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact keyword_docs_memory_and_all_stores_never_consult_the_cache`

### TC-030 — A stale or weakly matching accepted path is not used
- **Proves**: FR-007
- **Given** an accepted path one of whose functions has since been deleted and the code re-indexed, and a second accepted path whose intent a query matches below 0.8 **When** the user searches the first path's intent and that query over code **Then** neither prints a `Cached:` line, and both answer from the ordinary ranking
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact a_stale_or_weakly_matching_path_is_not_used`

### TC-031 — A tribal memory lifts the code hit it names and is named on it
- **Proves**: FR-008
- **Given** an embedding stand-in and functions A, first by keyword and by vector, and B, second by both, and a tribal memory with a preferred stance that matches the query and names B, every reference of it resolving **When** the user searches over code **Then** B ranks first with score `0.0405`, `via keyword+vector+memory`, followed by `   boosted by MEMORY_ID "MEMORY TITLE" (stance preferred)` and a JSON `boosted_by` entry with that id, title and stance; A follows with score `0.0328` and no boost line
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact a_tribal_memory_lifts_the_code_hit_it_names`

### TC-032 — A memory naming a file lifts the hits in that file
- **Proves**: FR-008
- **Given** functions A and B as before, B in a file no other candidate is in, and a matching tribal memory that names that file but no symbol **When** the user searches over code **Then** B ranks above A and names the memory behind its lift
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact a_memory_naming_a_file_lifts_the_hits_in_it`

### TC-033 — Memories that may not vote leave the ranking untouched
- **Proves**: FR-008
- **Given** functions A and B as before and, one at a time, a matching memory naming B that is raw, drafts, archived or pending; tribal and contested; tribal but superseded by a revision that names nothing; tribal with one reference that no longer resolves; or tribal with no reference at all **When** the user searches over code in each case **Then** A ranks above B every time, no hit carries a boost line or `memory` in its lists, and every score equals the one from the same store holding no memory
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact memories_that_may_not_vote_leave_the_ranking_untouched`

### TC-034 — A tentative memory's vote counts half
- **Proves**: FR-008
- **Given** functions C and D that every keyword and vector ranking ties, D's id sorting first so that D ranks first with no memory, and two tribal memories matching the query equally, a preferred one naming C and a tentative one naming D **When** the user searches over code **Then** C ranks above D, C naming the preferred memory and D the tentative one `(stance tentative)`
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact a_tentative_memory_vote_counts_half`

### TC-035 — A memory vote never adds a hit and lifts a score by at most 0.0082
- **Proves**: FR-008
- **Given** a store of sixty functions matching a query, one further function holding no word of the query and far from it by vector, and matching tribal memories naming that function and several of the sixty **When** the user searches over code with `--limit 100`, and the same search runs on the same store with those memories archived **Then** the function outside the query never appears, and no hit's score in the first run exceeds its score in the second by more than `0.0082`
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact a_memory_vote_never_adds_a_hit_and_lifts_by_at_most_the_bound`

### TC-036 — Memory votes apply only where code is searched on one store
- **Proves**: FR-008
- **Given** the A-and-B store whose matching tribal memory lifts B, registered as a workspace **When** the user searches over docs, over memory, and over code with `--all-stores` **Then** no hit in any of them carries a boost line, and the `--all-stores` run ranks A above B
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact memory_votes_apply_only_to_code_on_one_store`

### TC-037 — Every memory behind a lift is named
- **Proves**: FR-008
- **Given** functions A and B as before and two matching tribal memories naming B, one with a preferred stance and one with no stance **When** the user searches over code **Then** B carries two boost lines, one per memory, each with its id and title, reading `(stance preferred)` and `(stance none)`, and its JSON `boosted_by` lists both
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact every_memory_behind_a_lift_is_named`

### TC-038 — The memory filters narrow memory hits as recall did
- **Proves**: FR-009
- **Given** matching memories in the tribal, raw and pending tiers, a tribal memory revised once, and a memory recorded after a known date **When** the user searches over memory with no filter, with `--tier tribal`, with `--tier pending`, with `--include-superseded`, with `--as-of` set to the known date as a date and as a date-time **Then** the unfiltered run lists neither the pending memory nor the earlier revision; `--tier tribal` lists tribal memories alone; `--tier pending` lists the pending draft; `--include-superseded` adds the earlier revision marked ` [SUPERSEDED]`; and both `--as-of` runs omit the later memory
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact memory_filters_narrow_memory_hits_as_recall_did`

### TC-039 — A memory filter outside scope memory or with a bad value exits 2
- **Proves**: FR-009
- **Given** an indexed workspace **When** the user searches with `--tier tribal` and no scope, with `--scope code --as-of 2026-06-01`, with `--scope docs --include-superseded`, and over memory with `--tier gold`, `--as-of yesterday` and `--as-of 2026-13-45` **Then** each exits 2 and prints, after `Error: `, respectively `--tier applies to --scope memory only`, `--as-of applies to --scope memory only`, `--include-superseded applies to --scope memory only`, `--tier must be one of raw, drafts, tribal, archived, pending, got gold`, and `--as-of must be an ISO-8601 date, got` followed by each bad value
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact memory_filters_outside_scope_memory_or_with_bad_values_exit_two`

### TC-040 — `--all-stores` merges code hits from every registered store and names each workspace
- **Proves**: FR-010
- **Given** two registered workspaces each holding matching functions, documents and memories **When** the user searches with `--all-stores --scope code`, in text and with `--json` **Then** one list ordered by score holds code hits from both workspaces and no document or memory hit, each hit followed by `   workspace WORKSPACE_PATH` and carrying `workspace` in JSON, whose `errors` object is empty
- **Proof**: `cargo test -p cairn-cli --test search_stores -- --exact all_stores_merges_code_hits_and_names_each_workspace`

### TC-041 — `--all-stores` outside scope code exits 2
- **Proves**: FR-010
- **Given** registered workspaces **When** the user searches with `--all-stores` and no scope, and with each of `--scope docs`, `--scope memory` and `--scope all` **Then** each exits 2 with `Error: --all-stores searches code only; add --scope code` and runs no search
- **Proof**: `cargo test -p cairn-cli --test search_stores -- --exact all_stores_outside_scope_code_exits_two`

### TC-042 — A store that cannot be searched is named while the others answer
- **Proves**: FR-010
- **Given** three registered workspaces: one indexed with vectors, one indexed without any vectors, and one whose store database cannot be read **When** the user searches with `--all-stores --scope code`, in text and with `--json` **Then** the search exits 0 listing hits from the first two, the second's `via keyword`; a note reads `store WORKSPACE_PATH not searched: REASON.` for the third; and the JSON `errors` object holds the third workspace's path with its reason
- **Proof**: `cargo test -p cairn-cli --test search_stores -- --exact an_unsearchable_store_is_named_while_the_others_answer`

### TC-043 — No registered store, or none searchable, exits 1
- **Proves**: FR-010
- **Given** a home with no registered workspace, a home whose every registered store cannot be read, and a home whose workspace registry file is not parseable **When** the user searches each with `--all-stores --scope code` **Then** the first exits 1 with `Error: No stores are registered.`, the second with `Error: No store could be searched.`, and the third with an `Error:` line naming the registry file as not a parseable workspace registry
- **Proof**: `cargo test -p cairn-cli --test search_stores -- --exact no_registered_or_searchable_store_exits_one`

### TC-044 — `--include-callers` attaches up to five callers and callees to each code hit
- **Proves**: FR-011
- **Given** a matching function F with seven direct callers and two direct callees, a matching function G with none, and a call to a name two functions share so it cannot be resolved precisely **When** the user searches over code with `--include-callers`, then without it **Then** with it, F's block holds a `callers:` line of exactly five callers and a `callees:` line of its two callees, the ambiguous call appears on no such line, G's block holds neither line, and the JSON carries the same lists; without it no hit carries either
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact include_callers_attaches_up_to_five_callers_and_callees`

### TC-045 — `--kind` keeps only code hits of that kind
- **Proves**: FR-011
- **Given** a class and a function both named for the same query word, and an accepted path for that query whose cached symbols are functions only **When** the user searches over code with `--kind class` without the cache and with it **Then** both runs list the class and not the function, and the cached run ranks as it would without a cache hit
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact kind_keeps_only_code_hits_of_that_kind`

### TC-046 — `--include-callers` and `--kind` outside scope code exit 2
- **Proves**: FR-011
- **Given** an indexed workspace **When** the user searches with `--include-callers` and no scope, and with `--kind function --scope docs` **Then** each exits 2 with `Error: --include-callers applies to --scope code only` and `Error: --kind applies to --scope code only` respectively
- **Proof**: `cargo test -p cairn-cli --test search_cli -- --exact include_callers_and_kind_outside_scope_code_exit_two`

### TC-047 — MCP offers `search` with the CLI's parameters, order and defaults
- **Proves**: FR-012
- **Given** a workspace's MCP server **When** a client lists its tools **Then** `search` requires `query` and declares, in this order, `query`, `mode`, `scope`, `all_stores`, `limit`, `threshold`, `cache`, `include_callers`, `kind`, `tier`, `as_of`, `include_superseded`, with defaults `hybrid`, `all`, false, 20, 0.3 and true and each parameter's allowed values in its description; and its description says in one sentence that it ranks code, documents and memories in one list, that `scope` narrows the layers, that `mode` picks keyword, semantic or hybrid ranking, and that `wiki_read` opens a docs hit by page id and heading path
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact search_tool_offers_the_cli_parameters_order_and_defaults`

### TC-048 — MCP and the CLI list the same hits, ids, order and notes
- **Proves**: FR-012
- **Given** a workspace holding code, documents, memories and an accepted path **When** the same searches are made through `cairn search` and through MCP `search` — every scope in each mode, plus `--limit 3`, `--threshold 0.5`, `--no-cache`, `--include-callers`, `--kind`, and the memory filters — **Then** for each pair the result text and the CLI's text output list the same hits, ids, order, scores and notes, differing only where a flag is spelled as its parameter name
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact mcp_and_cli_list_the_same_hits_ids_order_and_notes`

### TC-049 — MCP refuses a bad parameter instead of clamping or ignoring it
- **Proves**: FR-012
- **Given** a workspace's MCP server **When** an agent calls `search` with `limit` 0, 1001 and the string "20"; `threshold` 1.5 and -1; `mode` "fuzzy"; `scope` "web"; an empty `query` and no `query`; `all_stores` true with no scope; `tier` with scope `code`; `include_callers` with scope `docs`; and `as_of` "yesterday" **Then** each returns an error result and no hit, its text naming the parameter and its allowed values — `limit must be an integer from 1 to 1000, got 0`, `threshold must be a finite number from 0.0 to 1.0, got 1.5`, `mode must be one of hybrid, semantic, keyword, got fuzzy`, `scope must be one of code, docs, memory, all, got web`, `query must not be empty` and the like, parameter names in place of flags
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact search_refuses_bad_parameters_instead_of_clamping`

### TC-050 — An MCP search with no hits suggests a wider scope or another mode
- **Proves**: FR-012
- **Given** a workspace's MCP server **When** an agent calls `search` over code in semantic mode for a query nothing matches **Then** the result is not an error and reads `No results for 'QUERY' (scope code, mode semantic). Try scope all or mode keyword.`
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact a_search_with_no_hits_suggests_a_wider_scope_or_another_mode`

### TC-051 — A hostile query is searched as plain text on both surfaces
- **Proves**: FR-012
- **Given** an indexed workspace and a record of its store and bundle **When** the user and an agent search with queries holding keyword-search operators and unbalanced quotes (`"ledger" OR 1=1; DROP`, `NEAR(`, `"`), control characters, and a 100,000-character query, in every mode **Then** each answers with hits or the no-result reply — never an internal or query-syntax error — and the store and bundle are unchanged afterwards
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact a_hostile_query_is_searched_as_plain_text`

### TC-052 — A path accepted under the old tool name still answers, unmigrated
- **Proves**: FR-013
- **Given** a knowledge bundle holding an accepted path recorded before this change under the tool name `semantic_search`, naming functions that still exist **When** the user searches its intent over code and an agent calls MCP `search` with it **Then** both answer from the route cache with the `Cached:` line naming that path and its functions as the hits, and the stored record is byte for byte as it was
- **Proof**: `cargo test -p cairn-cli --test search_cache -- --exact a_path_accepted_under_the_old_tool_name_still_answers`

### TC-053 — Recording a path accepts search and explore and refuses any other tool
- **Proves**: FR-013
- **Given** a workspace's MCP server **When** an agent calls `record_memory` with type `path` and tool `search`, with no tool, with tool `explore`, with tool `semantic_search` and with tool `story` **Then** the first three are recorded, and a later `search` for the first one's intent answers from it with a `Cached:` line; the last two return the error `tool must be explore or search, got "semantic_search"` and `tool must be explore or search, got "story"` and record nothing
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact record_path_accepts_search_and_explore_and_refuses_other_tools`

### TC-054 — The removed commands no longer exist
- **Proves**: FR-014
- **Given** an indexed workspace **When** the user runs `cairn semantic`, `cairn federated-search`, `cairn ask`, `cairn knowledge search`, `cairn wiki search` and `cairn memory search`, each with a query **Then** each exits 2 as an unrecognized subcommand and prints no result on stdout
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact removed_commands_no_longer_exist`

### TC-055 — MCP lists exactly the 19 tools and refuses the removed ones
- **Proves**: FR-014
- **Given** a workspace's MCP server **When** a client lists its tools and calls each of `search_symbols`, `semantic_search`, `federated_search`, `ask_compass`, `search_knowledge`, `wiki_search`, `knowledge_search` and `recall_memory` **Then** the list holds exactly `explore`, `find_definition`, `get_callers`, `get_callees`, `impact_analysis`, `path`, `repo_map`, `file_api`, `cross_repo_deps`, `visualize_graph`, `trace_flow`, `record_memory`, `knowledge_add`, `knowledge_status`, `trace_workflow`, `get_compass`, `generate_flow`, `wiki_read` and `search`, and each call returns the error result `Unknown tool: NAME`
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact mcp_lists_exactly_nineteen_tools_and_refuses_removed_ones`

### TC-056 — Nothing in the repository tells anyone to use a removed command or tool
- **Proves**: FR-015
- **Given** the repository tree **When** it is searched whole-word for each of the eight removed tool names and the six removed command phrases, and for every statement of the MCP tool count **Then** no match lies outside the change log, the query-model design note, the brainstorms and specs folders, the frozen corpora and fixture bundles, the simulated pre-change agent installs, the frozen ranking oracles of the retained symbol search, binary files, the route cache's legacy tool name, tests asserting a removed name is refused, and — among the CLI replay cases — the labels, arguments and recorded output of kept cases this change does not record or re-record, where the name is only a frozen-corpus symbol or a seeded memory title; every CLI replay case this change records or re-records holds no match at all; and every tool count says 19
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact no_file_names_a_removed_search_command_or_tool`

### TC-057 — The references document `cairn search` and MCP `search` with every option
- **Proves**: FR-015
- **Given** the CLI reference, the MCP tools reference and the README **When** they are read **Then** the CLI reference and the README document `cairn search` with each of its fourteen options, and the MCP tools reference and the README document `search` with each of its twelve parameters
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact references_document_search_with_every_option`

### TC-058 — Help, hints and the MCP routing instructions point to search
- **Proves**: FR-015
- **Given** an indexed workspace **When** the user reads `cairn --help`, the hint the agent hook gives when an agent runs a plain-text search through the shell, every `cairn doctor` hint and the routing instructions the MCP server sends at connection **Then** each names `cairn search` or `search` where it names a way to search, and none names a removed command or tool
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact help_hints_and_mcp_instructions_point_to_search`

### TC-059 — Refreshing installed agent files rewrites the removed names
- **Proves**: FR-015
- **Given** a workspace holding agent files installed before this change, naming removed tools and commands **When** the user runs `cairn install-agents --refresh` **Then** the refreshed files name `search` and none of the removed tools or commands
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact install_agents_refresh_rewrites_removed_names`

### TC-060 — The skill evals check against the new tool surface
- **Proves**: FR-015
- **Given** the skill evals and the changed tool and command surface **When** the evals are checked **Then** the check passes: no eval expects a removed tool or command
- **Proof**: `cargo xtask skill-evals`

### TC-061 — The flow benchmark runs without the removed approaches and does not regress
- **Proves**: FR-015
- **Given** the story-to-flow benchmark and its recorded baseline **When** it runs and compares against the baseline **Then** it reports no regression and no approach that drives a removed command
- **Proof**: `cargo xtask flow-bench --debug --compare`

### TC-062 — The benchmark reports recall@10 and top-3 hit rate, re-ranking on and off, per query class
- **Proves**: FR-016
- **Given** the committed fixture — the conduit-mini sources with seeded documents and memories and at least 10 labelled queries in each class — and the hash embedder **When** the search benchmark runs **Then** its report gives recall@10 and top-3 hit rate with memory re-ranking on and off for the class of queries some voting memory touches and for the class none touches, states each class's query count of at least 10, and states that queries ran in hybrid mode over every layer with the route cache off
- **Proof**: `cargo test -p xtask --test search_bench -- --exact report_gives_both_metrics_on_and_off_per_query_class`

### TC-063 — The quality gate passes on the committed fixture in the workspace test suite
- **Proves**: FR-016
- **Given** the committed fixture and the hash embedder **When** the workspace test suite runs the benchmark's quality gate **Then** recall@10 with re-ranking on is at least its value off on untouched queries, top-3 hit rate on is strictly greater than off on touched queries, and the gate passes
- **Proof**: `cargo test -p xtask --test search_bench -- --exact quality_gate_passes_on_the_committed_fixture`

### TC-064 — A failed condition makes the benchmark exit 1 naming it
- **Proves**: FR-016
- **Given** a labelled query set on which re-ranking lowers recall@10 on untouched queries and does not raise top-3 hit rate on touched ones **When** the benchmark runs over it **Then** it prints the report and exits 1, naming each failed condition with its on and off values
- **Proof**: `cargo test -p xtask --test search_bench -- --exact a_failed_condition_exits_one_naming_it`

### TC-065 — Given a repository path the benchmark only reports
- **Proves**: FR-016
- **Given** a small repository whose code the committed cairn-repo query set barely matches **When** `cargo xtask search-bench` runs with that repository's path **Then** it prints recall@10 and top-3 hit rate, on and off, per class, and exits 0 though the gate's conditions would fail
- **Proof**: `cargo test -p xtask --test search_bench -- --exact a_repository_path_run_only_reports_and_exits_zero`

### TC-066 — With an embedding server, search talks to that server alone
- **Proves**: NFR-001
- **Given** a recording stand-in as the configured embedding server and recording stand-ins at the address of every other service the workspace configures, a language-model agent among them **When** the user and an agent search in every mode and scope **Then** only the embedding stand-in receives requests, each carrying the query text alone, and every other stand-in receives nothing
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact search_talks_to_the_embedding_server_alone`

### TC-067 — With the hash embedder, search makes no network call, even when content names an address
- **Proves**: NFR-001
- **Given** the hash embedder, recording stand-ins at every address the workspace configures, and documents, memories and a query whose text holds links to a recording stand-in **When** the user and an agent search in every mode and scope, also with `--all-stores` **Then** no stand-in receives any request
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact hash_embedder_search_makes_no_network_call_even_when_content_names_an_address`

### TC-068 — A layer that cannot be searched is named while the others answer
- **Proves**: NFR-002
- **Given** a workspace with indexed code whose knowledge bundle is missing, and a second whose document store fails to open while its other layers are whole **When** the user searches every layer in each, and an agent does the same over MCP **Then** each answers with the hits of the layers that can be searched and exits 0 where there are hits; the first adds a note `Note: LAYER layer unavailable: REASON.` for each layer the bundle holds, the second `Note: docs layer partly unavailable (STORE): REASON.`, the JSON `notes` carrying the same text
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact an_unavailable_layer_is_named_while_the_others_answer`

### TC-069 — Search over every layer stays within the absolute p95 bound
- **Proves**: NFR-003
- **Given** the committed fixture and the hash embedder **When** the search benchmark times every fixture query, after one warm-up, at least five times each over every layer in hybrid mode and with the symbol hybrid pipeline of Baseline **Then** it prints both p95 latencies, their ratio as information and the quality report, and exits 0: in a release build the new p95 is at most 50 ms
- **Proof**: `cargo run --release -p xtask -- search-bench`

### TC-070 — Each CLI search records one metrics row named search
- **Proves**: NFR-004
- **Given** a workspace with telemetry active **When** the user runs a search with hits and a search with none **Then** each adds exactly one metrics row, with tool `search`, source `cli` and status `ok`
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact each_cli_search_records_one_metrics_row`

### TC-071 — Each MCP search records one row and the backend and empty-result events
- **Proves**: NFR-004
- **Given** a workspace's MCP server with telemetry active **When** an agent searches with hits in hybrid, semantic and keyword mode, and once with no hit **Then** each search adds exactly one row with tool `search`, source `mcp` and status `ok`; the hybrid and semantic searches record the backend event and the keyword search does not; and the no-hit search records the empty-result event with query kind `search`
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact each_mcp_search_records_one_row_and_its_events`

### TC-072 — Concurrent searches each record exactly one row
- **Proves**: NFR-004
- **Given** a workspace's MCP server with telemetry active **When** two clients each make ten searches at the same time **Then** exactly twenty rows named `search` are added, and every answer equals the one the same search gives alone
- **Proof**: `CAIRN_EMBED_BACKEND=hash cargo test -p cairn-daemon --test search_mcp -- --exact concurrent_searches_each_record_exactly_one_row`

### TC-073 — The metrics report its empty-result rate from search
- **Proves**: NFR-004
- **Given** a workspace with telemetry active in which an agent made four searches, one of them with no hit **When** the user runs `cairn metrics` **Then** the report gives an empty-result rate of 25% drawn from those searches
- **Proof**: `cargo test -p cairn-cli --test search_surfaces -- --exact metrics_report_the_empty_result_rate_from_search`

### TC-074 — The frozen MCP replays of the kept tools answer as before
- **Proves**: NFR-005
- **Given** the frozen MCP oracle replays of the 18 kept tools **When** they are replayed against the changed server **Then** every kept tool answers as recorded: the replay passes
- **Proof**: `cargo xtask parity --store self` [regression-suite]

### TC-075 — The frozen command-line replays of the kept commands read as before
- **Proves**: NFR-005
- **Given** the frozen command-line replays, of which only `--help`, `search --help`, `knowledge --help`, `memory --help`, `wiki --help`, `metrics` and `metrics --quality` were re-recorded **When** they are replayed against the changed command line **Then** every kept command answers as recorded: the replay passes
- **Proof**: `cargo xtask cli-golden` [regression-suite]

### TC-076 — Formatting and lint gates pass
- **Proves**: NFR-005
- **Given** the changed workspace **When** the formatter check and the lint check with warnings as errors run **Then** both pass
- **Proof**: `cargo fmt --all -- --check && cargo clippy --workspace --all-targets -- -D warnings`

### TC-077 — The quality ratchets pass
- **Proves**: NFR-005
- **Given** the changed workspace, its docs, flows, skills and module map **When** the quality-ratchet bundle runs **Then** every ratchet passes
- **Proof**: `make gates`

### TC-078 — A memory votes only for candidates inside the top max(50, limit) of a code list
- **Proves**: FR-008
- **Given** an embedding stand-in, seventy functions matching a query that the keyword and vector rankings place in the same order, and a matching tribal memory naming the functions ranked 45th and 55th by both **When** the user searches over code with the default limit of 20, then with `--limit 60` **Then** with the limit of 20 the 45th function is lifted into the list and names the memory behind it, while the 55th, outside the top 50, appears nowhere and receives no vote; with `--limit 60` both carry the memory's boost line, the 55th ranking above where it ranks with the memory archived
- **Proof**: `cargo test -p cairn-cli --test search_memory -- --exact a_memory_votes_only_inside_the_top_max_fifty_or_limit`

### TC-079 — Only the seven named command-line replay cases were re-recorded
- **Proves**: NFR-005
- **Given** the command-line replay cases recorded at Baseline and the cases recorded now **When** every case kept from Baseline is compared with its Baseline recording **Then** only `--help`, `search --help`, `knowledge --help`, `memory --help`, `wiki --help`, `metrics` and `metrics --quality` differ; every other kept case reads exactly as at Baseline; and none of the seven, as now recorded, names a removed command or the old telemetry key
- **Proof**: `cargo test -p cairn-cli --test search_removal -- --exact only_the_seven_named_cli_replay_cases_were_re_recorded`
