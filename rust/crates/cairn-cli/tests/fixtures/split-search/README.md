# split-search

What Cairn 0.28.0 (commit 426c6110) stores and answers for one small project, with the `hash`
embedder. Tests compare a changed Cairn with it. Only `bundle/knowledge` and `bundle/memory` are
written by hand; everything recorded comes from `record.sh`, never from a changed build.

## Contents

| Path | What it is |
|---|---|
| `project/` | Python and TypeScript sources, one repository |
| `docs/` | Two documents for `cairn wiki import` |
| `baseline.kg` | Index with vectors of code (single, multi and vector index), documents, knowledge and memories, and recorded activity: agent searches and one embedding debt |
| `bundle/` | Its knowledge folder: ten knowledge documents, eleven tribal memories, two imported pages |
| `answers/` | Recorded output |

The memory "Purge the cached page on delete" votes for `delete_article_cache`, not for the symbol
named `delete_article`.

## Using it

Lay it out in an empty folder `<DIR>`:

| From | To |
|---|---|
| `project/` | `<DIR>/repo`, plus an empty `<DIR>/repo/.git` (the folder name is the repository id) |
| `docs/` | `<DIR>/docs` |
| `baseline.kg` | `<DIR>/index.kg` |
| `bundle/` | `<DIR>/.knowledge` |

Run in `<DIR>` with `HOME` and `CAIRN_HOME` set to `<DIR>/home`, `CAIRN_KNOWLEDGE` to
`<DIR>/.knowledge`, `CAIRN_EMBED_BACKEND=hash` and `COLUMNS=300`, and pass `--db <DIR>/index.kg`.
Without `CAIRN_KNOWLEDGE`, `wiki import` writes into the folder of the workspace's central store.

## Answers

A case is `{args, exit, json or stdout, stderr}`.

| File | Holds |
|---|---|
| `code.json` | Code searches by words, names, qualified names and wildcards, `keyword` and `hybrid`, limit 100. `hybrid` also holds hits that only vectors found |
| `knowledge.json` | `--scope docs` and `memory` in all three modes, with changed thresholds and limits |
| `all.json` | Searches over every layer |
| `embed.json` | `wiki import`, `knowledge embed` and `memory embed` on an index without vectors, then a recorded memory, `memory evolve` to give it a vector, and a search by meaning |
| `vectors.json` | The stored vectors after those embedding commands, and after saving the memory |
| `mcp.json` | The agent tool `search` (name, description, parameters) and some of its answers |
| `help.json` | `search --help` |
| `activity.json` | `metrics --quality` and `--builds`, event counts and vector counts of `baseline.kg` |

Masked: `<DIR>`, `<STORE>` (central store folder), `<TIME>`, `<SECONDS>`, `<ID>` (random suffix of the
recorded memory).

## Commands

From the repository root. `CAIRN` is a release build of the sources of `git archive 426c6110`; the
script needs `jq`, `sqlite3` and `curl`, and starts its own server on a random local port.

Check that the answers are still the same, both from a fresh recording and from the committed
`baseline.kg`; nothing in this folder is written:

```sh
rust/crates/cairn-cli/tests/fixtures/split-search/record.sh CAIRN SCRATCH_DIR
```

Record again, replacing `baseline.kg`, `bundle/` and `answers/`:

```sh
rust/crates/cairn-cli/tests/fixtures/split-search/record.sh CAIRN SCRATCH_DIR --record
```
