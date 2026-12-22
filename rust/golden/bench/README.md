# Story-to-flow benchmark corpus

Inputs and the recorded baseline of `cargo xtask flow-bench`.

- `conduit-mini/` — a small layered TypeScript API (routes → controllers →
  services → repositories) with eight features: register, login, current user,
  create article, delete article, favorite article, follow profile, add
  comment. Written for this benchmark; it never runs.
- `stories/<name>.md` — plain story text with numbered acceptance criteria,
  the only input cairn receives.
- `stories/<name>.expected.json` — the answer: `steps` is the ordered flow
  as `file` + `symbol`; `criteria` gives, per `AC<n>` in story order, the
  `file`, `symbol` and `evidence` line that satisfies it.
- `gaps.json` — planted gaps: each replaces one exact `find` string in
  `file` with `replace` in a temp copy, which breaks exactly one
  `criterion` of `story`.
- `reworded/` — the stories told in business words (`<name>.md`, same answers)
  and `terms.json`, the business terms that map those words to the code's. The
  `reworded` pass runs them without and then with the terms, against the flows
  the `repeat` pass confirmed.
- `baseline.json` — the recorded report `--compare` gates against.
- `agent-eval/` — tasks and baseline of `cargo xtask agent-eval`, which runs
  a real agent on this fixture (local only; see its README).
- `search/` — the corpus of `cargo xtask search-bench`: documents, memories,
  knowledge and generated pages seeded over this fixture, and the labelled
  search queries (see its README).

`cargo test -p xtask flow_bench` checks the corpus contract: every expected
symbol is defined in its file, every evidence line is present, the answer
lists as many criteria as the story, and every gap applies exactly once.

## Answer contract

The harness reads a JSON answer generically. When the answer has a
top-level `steps` array, only that array holds the returned steps; otherwise
any object with a symbol key (`symbol`, `name` or `qualified_name`) and a
file key (`file`, `file_path` or `path`, optionally `:line`) is a
returned step, in document order. Any object with
a criterion id (`criterion`, `criterion_id`, `ac`, or an `id` like
`AC2`) and a `status` is a verdict: `missing`/`gap`/`unsatisfied`
reports a gap, `satisfied`/`found`/`met`/`covered` with a symbol (on
the object or a nested one) locates the criterion. The harness runs
`cairn story --json --db <store> --knowledge <bundle> "<story text>"` when the binary offers
that subcommand and makes it the primary approach.

After the approaches, the `repeat` pass answers each story on the clean
store (run 1), confirms it with `cairn story --confirm`, and answers it
again (run 2), passing `--knowledge` so the confirmed flow lands in the
store's bundle. Run 2 counts as a cache hit when its JSON has a `cached`
object; a hit on run 1 (before that story was confirmed) is an early hit, a
false match against another story's flow. Run 2 is scored like any answer.
