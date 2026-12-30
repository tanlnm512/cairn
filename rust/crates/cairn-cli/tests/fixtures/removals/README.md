# removals

What Cairn 0.29.0 (commit 74209c94) stores and answers for a small project whose knowledge folder
holds knowledge documents, memories of every tier, imported documents and every kind of leftover
file, with the `hash` embedder. Tests compare a changed Cairn with it. `project/`, `docs/` and
`entries/` are written by hand; `bundle/`, `baseline.kg` and `answers/` come from `record.sh`,
never from a changed build.

## Contents

| Path | What it is |
|---|---|
| `project/` | Python and TypeScript sources; `loop/ring.py` is one name in a cycle that reaches 111 symbols |
| `docs/linked/`, `docs/typed/` | Imported with `wiki import` and ingested with `knowledge ingest` |
| `entries/` | Hand-written entries and leftover files; the leftover compass guide, wiki page and tasks are 0.29.0 output with fixed times |
| `bundle/` | The knowledge folder as 0.29.0 left it: `entries/`, the documents and a promoted memory |
| `baseline.kg` | Index of `project/` with vectors and, after `dataflow build`, a filled `dataflow` table |
| `answers/` | Recorded output |
| `compat.sh` | 0.29.0 over a store and folder that a changed build wrote |
| `measure.sh` | Speed, binary size and Rust lines of a changed build next to the Baseline |

Leftover files are `_tasks/` (pending, in progress, dropped, done, failed and a waiting `doc-link`
task), `_wiki/`, `wiki/pages/`, `reports/architecture/` and `compass/shop.md`. The two promoted
memories under `compass/` and the one under `wiki/features/` are no leftovers.

## Using it

Lay it out in an empty folder `<DIR>`:

| From | To |
|---|---|
| `project/` | `<DIR>/repo`, plus an empty `<DIR>/repo/.git` |
| `docs/` | `<DIR>/docs` |
| `baseline.kg` | the store that `cairn init --no-build --workspace <DIR>` names |
| `bundle/` | `<DIR>/.knowledge`, with `<DIR>` replaced in the files |

Then run `cairn sync --workspace <DIR>` once, because the copies have new times. Run in `<DIR>` with
`HOME` and `CAIRN_HOME` set to `<DIR>/home`, `CAIRN_KNOWLEDGE` to `<DIR>/.knowledge`,
`CAIRN_EMBED_BACKEND=hash`, `COLUMNS=300`, `TZ=UTC`, no other `CAIRN_*` variable and `PATH` without
any agent client. `<DIR>/home/Library/LaunchAgents/dev.cairn.mcp.plist` names port 1, so that no
command probes a running server. A `clean` copy has no leftover file.

## Answers

A case is `{args, exit, json or stdout, stderr}`, an agent tool call `{tool, arguments, result,
isError, structured}`, and written files are `{path, content}`.

| File | Holds | Copy |
|---|---|---|
| `unknown.json` | Unknown commands and unknown options of kept commands | none |
| `graph.json` | `def`, `callers`, `callees`, `impact`, `path`, `grep`, `deps`, `tree`, `map`, `rationale`, `viz`, `blast` | clean |
| `stories.json` | `story`, confirmed flows, flow skills, terms | clean |
| `search.json`, `context.json`, `checks.json` | `search` in every scope, `context`, `validate`, `validate-paths`, `verify` | clean |
| `leftovers.json` | The checks, `suggest` and `export` with leftovers, one badly formed and one naming a missing path | full |
| `uninstall.json` | `uninstall` dry and real, with the files removed and kept; `terms/` is left out, which 0.29.0 refuses | full, leftovers only |
| `mcp.json` | Every agent tool but `get_compass` and `generate_flow`, and the tool list | clean |
| `generate-flow.json` | `generate_flow` as a workflow with the files it wrote, and the read-only answers for writes | full |
| `knowledge.json`, `memory.json`, `documents.json` | The knowledge, memory and document commands with the files they changed | clean, empty |
| `skill.json` | `skill generate` for a module without a guide, also with the memory that names a missing symbol | clean |
| `collision.json` | `impact` on the cycle, with and without the `dataflow` table | clean |
| `tables.json` | Tables, columns and dataflow rows of `baseline.kg` | recorded store |
| `reports.json` | `status` (full, clean, empty folder), `metrics`, `islands`, `doctor`, `report` | various |
| `dashboard.json` | Document pages and data answers; `/editor/file` over a leftover guide | clean, full |
| `capture.json` | `memory capture` with a stand-in agent and the session-end hook | clean |
| `keys.json` | Key paths of every JSON answer above | |
| `packages.json` | Outside packages of the program and the extension | |
| `bundle-files.json` | SHA-256 of every file of `bundle/` | |

Masked: `<DIR>`, `<ROOT>` (scratch folder), `<STORE>`, `<TIME>`, `<TODAY>`, `<SECONDS>`, `<AGE>`,
`<SIZE>`, `<N>` (durations and byte counts), `<TASK>`, `<ID>` (random memory suffix), `<PID>`,
`<PORT>`, `<VERSION>`. The exact patterns are `mask` in `record.sh`. The answers were recorded on
macOS; `report` names the platform and the SQLite version.

A memory's score decays with its age, so `record.sh --check` and the test that replays these answers
move the `generated.at` of the copied entries on by the time since the recording.

## Commands

The scripts need `git`, `jq`, `sqlite3`, `curl`, `perl` and `shasum`, and a clone that holds
74209c94. Without a Baseline binary `record.sh` builds one from `git archive 74209c94` with
`rust/target` as target folder.

Check that the answers are still the same, both from a fresh recording and from the committed
`baseline.kg`; nothing in this folder is written:

```sh
rust/crates/cairn-cli/tests/fixtures/removals/record.sh --check [CAIRN [SCRATCH_DIR]]
```

Record again, replacing `baseline.kg`, `bundle/` and `answers/`, or only build the Baseline binary:

```sh
rust/crates/cairn-cli/tests/fixtures/removals/record.sh --record [CAIRN [SCRATCH_DIR]]
rust/crates/cairn-cli/tests/fixtures/removals/record.sh --binary OUT
```

Compare a changed release build with the Baseline:

```sh
rust/crates/cairn-cli/tests/fixtures/removals/compat.sh CAIRN BASELINE_CAIRN [SCRATCH_DIR]
rust/crates/cairn-cli/tests/fixtures/removals/measure.sh CAIRN BASELINE_CAIRN [SCRATCH_DIR]
```
