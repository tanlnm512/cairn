# knowledge-graph

What Cairn 0.28.0 (commit cf57e71f) stores and answers for a small project whose knowledge folder
holds entries of every kind and tier, with the `hash` embedder. Tests compare a changed Cairn with
it. `project/`, `docs/` and `entries/` are written by hand; `bundle/`, `baseline.kg` and `answers/`
come from `record.sh`, never from a changed build.

## Contents

| Path | What it is |
|---|---|
| `project/` | Python and TypeScript sources, one repository |
| `docs/linked/` | Imported into the bundle with `wiki import`; they link to each other, to code and to entries |
| `docs/plain/` | Markdown, PDF and DOCX that name no code and no entry, one unreadable file, one made-up credential |
| `docs/typed/` | Markdown with a draft and a replaced decision, ingested into the bundle and used for the import answers |
| `entries/` | The hand-written entries and the pages that are no entries |
| `bundle/` | The knowledge folder as 0.28.0 left it: `entries/` plus imported and ingested documents and waiting `doc-link` tasks |
| `baseline.kg` | Index of `project/` after `knowledge rebuild`, so with `derived` rows, and with vectors |
| `answers/` | Recorded output |
| `measure.sh` | Time of a changed build next to the Baseline, on this repository |

What the entries hold:

- `shop/mailer.py` is named by no entry. No answer about `send_receipt`, `format_amount` or
  `notify_customer` may gain a linked entry.
- `cancel_order` is a method defined once, `save` is defined in three files, `OrderView` is an
  interface, and two files are named `config.py`.
- `refund-policy` and `cancel-window` hold a mirrored `inferred` link; they and `stock-first` share
  the tag `orders`; `refund-policy` names a missing entry.
- `no-refund-before-the-release` is dated far ahead, because `memory review` deletes a pending
  memory that is 14 days old. The other memories have past dates: `update` and `memory decay` may
  archive them.

## Using it

Lay it out in an empty folder `<DIR>`:

| From | To |
|---|---|
| `project/` | `<DIR>/repo`, plus an empty `<DIR>/repo/.git` (the folder name is the repository id) |
| `docs/` | `<DIR>/docs` |
| `baseline.kg` | `<DIR>/index.kg` |
| `bundle/` | `<DIR>/.knowledge`, with `<DIR>` replaced in the files |

Run in `<DIR>` with `HOME` and `CAIRN_HOME` set to `<DIR>/home`, `CAIRN_KNOWLEDGE` to
`<DIR>/.knowledge`, `CAIRN_EMBED_BACKEND=hash`, `COLUMNS=300`, `TZ=UTC` and no other `CAIRN_*`
variable. The server of `mcp.json` runs in `<DIR>` too; from there `explore` finds no source file.

The answers of imports and `ingest` start instead from an indexed project with an empty knowledge
folder: no `baseline.kg`, no bundle, and `cairn index --workspace <DIR>` first. Each entry of
`cases` belongs to such a project; `states` lists what it left behind, in the same order.

## Answers

A case is `{args, exit, json or stdout, stderr}`.

| File | Holds |
|---|---|
| `impact.json` | `impact` and `impact --json` for the symbols no entry names, and for an unknown one |
| `mcp.json` | Every agent tool (name, description, parameters), and `explore` and `impact_analysis` for the same symbols |
| `search.json` | Searches over documents and memories after the `derived` rows are deleted from the store: what must stay |
| `search-derived.json` | The same searches on `baseline.kg` as it is: a document search also adds documents that share a tag |
| `graph.json` | `islands`, `list`, and `related` and `chain` for every knowledge document, an unknown id and a memory |
| `dashboard.json` | Status and `<main>` of the knowledge pages and the graph data, for the bundle and for a project without links |
| `import-pages.json` | `wiki import` of `docs/plain`: trial, real, again, `--no-redact`, failures; files and passage vectors |
| `import-typed.json` | `knowledge import` of `docs/typed`, plain and with `--type`, `--tags`, `--affects` |
| `ingest.json` | `knowledge ingest` with each option, with and without `--ingest`; files and outboxes |
| `options.json` | Usage, arguments and options (value name, default, possible values) of every command |
| `shapes.json` | Exit code and JSON key paths of calls run in this order on one copy |

Masked: `<DIR>`, `<STORE>` (central store folder), `<TIME>`, `<SECONDS>`, `<TASK>` (task id), `<ID>`
(random suffix of a memory recorded during the calls), `<PORT>`. The exact patterns are `mask` in
`record.sh`.

## Commands

The scripts need `git`, `jq`, `sqlite3`, `curl` and `perl`, and a clone that holds cf57e71f. Without a
Baseline binary they build one from `git archive cf57e71f` with `rust/target` as target folder.

Check that the answers are still the same, both from a fresh recording and from the committed
`baseline.kg`; nothing in this folder is written:

```sh
rust/crates/cairn-cli/tests/fixtures/knowledge-graph/record.sh --check [CAIRN [SCRATCH_DIR]]
```

Record again, replacing `baseline.kg`, `bundle/` and `answers/`:

```sh
rust/crates/cairn-cli/tests/fixtures/knowledge-graph/record.sh --record [CAIRN [SCRATCH_DIR]]
```

Time a release build of the changed code next to the Baseline: medians of five runs after one
warm-up, a short command as the mean of twenty calls, with 800 entries of fixed content. `suggest`
is timed only when the binary has it.

```sh
rust/crates/cairn-cli/tests/fixtures/knowledge-graph/measure.sh CAIRN [BASELINE_CAIRN [SCRATCH_DIR]]
```
