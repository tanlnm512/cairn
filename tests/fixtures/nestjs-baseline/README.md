# nestjs-baseline

Results saved from the released Cairn that existed before routes, declared receiver types and
inferred links. Tests compare a changed Cairn with them. The files are never edited by hand and
never recorded from a changed build.

Each folder holds the small source project it was recorded from. A project has no `.git`: a test
copies it to a folder named `repo`, because that name is the repository id, and adds the marker there.

| Folder | Recording |
|---|---|
| `commands` | `cases.json`: arguments, exit code and output of `init`, `build` and `update`, in the order they ran |
| `links` | `links.tsv`: every link of a project in six languages, read with `links.sql`. No call in it has a receiver with a known declared type |
| `router-story` | `story.txt` and `story.json`: the report for `story.md` on a project that registers `router.post(...)` |
| `older-index` | `store.kg`: an index of TypeScript and Python code with an `implements` link and a `@Controller` class, without routes and inferred links |

`commands/cases.json`:

- The commands ran in `<DIR>/repo` with `HOME` and `CAIRN_HOME` set to `<DIR>/home`. `<DIR>/empty` is a
  repository without source files, and `<DIR>/missing` does not exist.
- `repo` was a git repository with two commits, first `tools`, then `src`.
- `<DIR>` and `<STORE>` stand for the temporary folder and the store folder named after it. Times and
  counts are as printed.
- `env` has to be set for a replay: it keeps lines from wrapping where a path is long.
- `append` is the text added to a file before that command.

To record again, from the repository root:

```sh
tests/fixtures/nestjs-baseline/record.sh path/to/released/cairn path/to/scratch
```

It needs `git`, `jq` and `sqlite3`.
