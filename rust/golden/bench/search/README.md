# Search benchmark corpus

Inputs of `cargo xtask search-bench`: a seeded knowledge bundle and
documents over the `../conduit-mini/` sources, the labelled fixture
queries the quality gate scores, and the query set of the cairn-repo
report. Every query runs with the defaults (`hybrid` mode, scope `all`)
and the route cache off, once with memory re-ranking on and once with it
off.

## Code scope and latency

The queries whose labels are all `code:` run once more with scope code,
limit 10 and memory votes on. The bench prints how many have a labelled
symbol in the first 3 and in the first 10 hits, and on the fixture fails
below 9 and 14.

The timing covers every query with the defaults, then the code queries with
the defaults and with scope code: one warm-up round and five timed rounds
each. In a release build the median of the rounds' p95 must stay within
50 ms. With `--repo` the figures and timings are only reported.

- `documents/` — markdown imported with `cairn knowledge import`; each file
  becomes the document page `wiki/documents/<file stem>`.
- `seed/` — concept files copied verbatim into the fixture bundle; the
  path under `seed/` is the bundle-relative concept id.
  - `memory/` — memories. The tribal memories are the voters: latest
    revision, stance `preferred`, `tentative` or none, and every backtick
    reference resolves in conduit-mini. The rest must never vote: a
    `contested` tribal memory, a tribal memory with a reference to a
    symbol that does not exist (refs-verified 0.5), a superseded
    revision, a `raw`, an `archived` and a `pending` memory.
  - `knowledge/` — knowledge documents.
  - `wiki/pages/` and `compass/` — generated pages; no query expects one.
- `queries.json` — the fixture queries.
- `term-queries.json` — queries in business words, run last without and then
  with the terms of `../reworded/terms.json`; each labelled symbol must reach
  the top 10 once the terms are known.
- `cairn-queries.json` — the query set run over a cairn checkout given
  by path; it only reports.

## Query files

Each query has an `id`, the `query` text and its `relevant` labels.
A label is a search hit id, except for code:

- `code:FILE#NAME` — the symbol named NAME defined in FILE (path from
  the indexed repository root); it resolves to that symbol's `sym:` id
  in the built store and must resolve to exactly one symbol;
- `doc:PAGE_ID#N` — passage N of an imported document page; passage 0
  is the text under the page title, then one passage per heading;
- `know:`, `mem:` — the knowledge document or memory with that
  bundle-relative concept id.

In `queries.json` each query also has a `class`:

- `touched` — exactly one voting memory, named by `voter`, matches the
  query and references a code candidate of it. The query names a module
  (for example `token service`); the keyword ranking lists that module's
  symbols, and the labelled symbol sits below the top three until the
  voter's re-ranking lifts it.
- `untouched` — no voting memory matches the query. Some of these
  queries are matched by the non-voting memories, which must leave the
  ranking unchanged.

A run classes a query as touched when at least one of its hits with
re-ranking on names a boosting memory; the class in `queries.json` must
agree with that. `cairn-queries.json` carries no class: the memories of
a cairn checkout are not committed, so each query takes the class its
run gives it.

## Keeping the classes apart

Memory matching is by query token substring, so the corpus keeps
vocabularies disjoint:

- each touched query's words (`token`, `auth`, `profile`, `follow`,
  `comment`, `favorite`, `article`, `errors`, `password`, `user`, `db`
  and the layer words `service`, `repository`, `middleware`) appear only
  in its own voter, and in no other memory a search can return;
- no untouched query shares a word with any voting memory;
- each voter references one symbol and no file, since a file reference
  votes for every candidate in that file alike.

Edit a memory or a query only with these rules in view, then rebuild the
fixture with `cargo xtask search-bench --build-fixture`.
