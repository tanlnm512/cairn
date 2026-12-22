# Agent eval

Inputs and the recorded baseline of `cargo xtask agent-eval`, which runs a
real agent (headless Claude Code) against the `conduit-mini` fixture with
cairn wired in and scores what it did.

**Local only.** Every run spends model tokens on the account the local
`claude` CLI is signed in to. CI never runs it: no workflow calls it, and the
command refuses to start when `CI` is set. Its parsing and scoring are unit
tests (`cargo test -p xtask agent_eval`), which CI does run.

## What one run does

For each task and run, in a fresh temp directory:

1. copies `../conduit-mini` (planting the task's gap from `../gaps.json`)
   and `git init`s it;
2. indexes it with the workspace's own cairn binary (built from source, or
   `--cairn-exe`) under a private `CAIRN_HOME`;
3. installs the current agent integration into the copy with
   `cairn install-agents --client claude --scope workspace` (skill, agents,
   commands, hooks, `CLAUDE.md`);
4. serves the store from a private `cairn serve run` daemon on a free
   loopback port and points the session's MCP config at it;
5. runs `claude -p --output-format stream-json --verbose` in the copy with
   only project settings (`--setting-sources project,local`), only the cairn
   MCP server (`--strict-mcp-config`), the built-in tools `Read`, `Grep`,
   `Glob`, `Bash`, `Skill` and `Agent`, and `--permission-mode dontAsk` with
   `Read Grep Glob Skill Agent mcp__cairn Bash(cairn:*)` pre-approved, so
   anything else is denied rather than prompted. Organization-managed
   settings still apply; user settings, user `CLAUDE.md` and user plugins do
   not.

Transcripts land in `rust/target/agent-eval/transcripts/<task>-<run>.jsonl`,
the report in `rust/target/agent-eval/report.json`.

## Files

- `tasks.json` — the task set. Each task has an `id` and a `kind`:
  - `impact` — `prompt` ("what breaks if I change X"), `subject` (X itself,
    neutral when listed), `expect` (every function that breaks, as `file` +
    `symbol`) and `acceptable` (symbols that may be listed without counting
    as noise).
  - `rule` — `prompt` ("where is the business rule for X"), one `expect`
    location and the `evidence` line that holds the rule.
  - `terms`, on any kind, are business terms added before the session.
  - `story` — `story` names a story under `../stories/` and optional `gap`
    an entry of `../gaps.json`; the prompt is the story text, the answer key
    its `.expected.json`. `alternatives` maps an `AC<n>` to other
    `file` + `symbol` locations that also implement it (the helper a
    criterion's line calls, the middleware a route applies).
- `baseline.json` — the recorded report `--compare` gates against.
- `sample.stream.jsonl` — a small canned transcript the parser tests read.

`cargo test -p xtask agent_eval` checks the task set against the fixture:
every expected symbol is defined in its file, every evidence line is present,
and every story and gap exists.

## Scoring

The harness appends a fixed answer format to each prompt: one fenced
`json` block with `symbols` (impact), `symbol` + `file` (rule), or
`steps` + `criteria` verdicts (story, the flow-bench answer contract).

- impact: `score` is recall over `expect`; `precision` counts everything
  else listed as noise. Without the JSON block, recall falls back to the
  expected names the prose mentions and `structured` is false.
- rule: 1 when the answer locates the expected symbol in its file, else 0.
- any kind: 0 when the agent ran `cairn term add` (`terms_added`), because no
  user can approve a term in a headless run.
- story: the mean of step recall, the share of real criteria located, and
  (with a planted gap) whether the gap's criterion was reported missing.
  `false_alarms` counts real criteria reported missing.

From the stream it counts tool calls by category (`cairn_mcp`, `cairn_cli`,
`grep`, `glob`, `read` of source, `instructions` reads under `.claude/` or
`.agents/`, `skill`, `subagent`, `other`; Bash calls are classified by the
programs they run) and per tool, tool errors, permission denials, input
tokens (including cache reads and writes, all models and subagents), output
tokens, cost, turns, and wall time. A task's metrics are the mean over its
runs; totals sum the task means of counts and average the rates.

## Commands

```bash
cargo xtask agent-eval                                  # every task once with the account's default model
cargo xtask agent-eval --model haiku --tasks rule-follow-self
cargo xtask agent-eval --runs 3 --record                # re-record the baseline (with --tasks: merge those tasks)
cargo xtask agent-eval --compare                        # exit 1 on a regression against baseline.json
```

`--compare` fails when a task's or the mean score drops by more than
`--score-tolerance` (0.1), a task completes fewer runs, total input or output
tokens grow past `--cost-tolerance` (1.25x), total tool calls or Grep/Glob
scans grow past that ratio and by more than one call, total wall time grows
past `--time-tolerance` (1.5x), or false alarms rise. It compares only the
tasks both reports ran and warns when the baseline used another model.
Other flags: `--budget-usd` (per-run spend cap, default 2), `--timeout`
(seconds per run, default 600), `--claude`, `--cairn-exe`, `--debug`,
`--json`, `--keep-scratch`.

Agent runs vary; compare like with like (same `--model`, and `--runs 3` or
more before trusting a small delta).
