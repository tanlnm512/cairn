#!/usr/bin/env bash
# Records the results in this folder. Usage: record.sh CAIRN_BINARY SCRATCH_DIR
# Pass the released binary that the change under test is compared with, never a changed build.
set -euo pipefail

[ $# -eq 2 ] || { echo "usage: record.sh CAIRN_BINARY SCRATCH_DIR" >&2; exit 2; }
cairn="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
here="$(cd "$(dirname "$0")" && pwd -P)"
mkdir -p "$2"
root="$(mktemp -d "$(cd "$2" && pwd -P)/record.XXXXXX")"
trap 'rm -rf "$root"' EXIT

unset CAIRN_WORKSPACE CAIRN_DB CAIRN_KNOWLEDGE CAIRN_READ_ONLY CAIRN_NO_REFRESH
export CAIRN_TELEMETRY=off CAIRN_EMBED_BACKEND=hash CAIRN_RERANK=0
# Wide enough that no line wraps at a place that depends on the length of a path.
export COLUMNS=300
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid

start() {
  dir="$root/$1"
  mkdir -p "$dir/home" "$dir/empty/.git"
  cp -R "$here/$1/project" "$dir/repo"
  export HOME="$dir/home" CAIRN_HOME="$dir/home"
  cd "$dir/repo"
}

mask_paths() {
  sed -E -e "s#$dir#<DIR>#g" -e 's#<DIR>/home/[0-9a-f]{16}#<DIR>/home/<STORE>#g' "$1"
}

append() {
  printf '%s' "$2" >> "$1"
  appended="$(jq -n --arg path "$1" --arg text "$2" '{append: {path: $path, text: $text}}')"
}

record_case() {
  local label="$1" code=0
  shift
  "$cairn" "$@" > "$dir/stdout" 2> "$dir/stderr" < /dev/null || code=$?
  mask_paths "$dir/stdout" > "$dir/stdout.masked"
  mask_paths "$dir/stderr" > "$dir/stderr.masked"
  jq -n --arg label "$label" --argjson appended "$appended" --argjson exit "$code" \
    --rawfile stdout "$dir/stdout.masked" --rawfile stderr "$dir/stderr.masked" \
    '{label: $label} + $appended + {args: $ARGS.positional, exit: $exit, stdout: $stdout, stderr: $stderr}' \
    --args -- "$@" >> "$dir/cases"
  appended='{}'
}

record_commands() {
  start commands
  appended='{}'
  git init -q -b main .
  git add tools && git commit -q -m "python"
  git add src && git commit -q -m "typescript"
  record_case "init without a build" init --no-build
  record_case "init" init --workspace .
  record_case "init again" init
  record_case "init with hooks" init --with-hooks
  record_case "init in a missing folder" init --workspace ../missing
  record_case "init with a wrong option" init --unknown
  record_case "build" build
  record_case "build into a named store" build --workspace . --db ../named.kg
  record_case "build one repository" build --repo repo --workspace . --db ../named.kg
  record_case "build staged" build --staging --workspace . --db ../named.kg
  record_case "build with closure" build --with-closure --workspace . --db ../named.kg
  record_case "build without source files" build --workspace ../empty --db ../empty.kg
  record_case "build one repository staged" build --staging --repo repo
  record_case "build with a wrong option" build --unknown
  record_case "update without changes" update
  append tools/count.py $'\n\ndef count_lines(text):\n    return len(text.splitlines())\n'
  record_case "update after an edit" update --workspace . --db ../named.kg
  append src/text.ts $'\nexport function shout(text: string): string {\n  return capitalize(text) + "!";\n}\n'
  record_case "update one file" update --file src/text.ts --workspace . --db ../named.kg
  record_case "update a git range" update --repo repo --diff-ref HEAD~1..HEAD --no-decay --workspace . --db ../named.kg
  record_case "update with a knowledge folder" update --knowledge ../knowledge --workspace . --db ../named.kg
  record_case "update with a wrong option" update --unknown
  jq -s '{env: {COLUMNS: "300"}, cases: .}' "$dir/cases" > "$here/commands/cases.json"
}

record_links() {
  start links
  mkdir .git
  "$cairn" build --workspace . --db ../store.kg > /dev/null
  sqlite3 -list -separator $'\t' ../store.kg < "$here/links/links.sql" > "$here/links/links.tsv"
}

record_router_story() {
  start router-story
  mkdir .git
  "$cairn" build --workspace . --db ../store.kg > /dev/null
  "$cairn" story --db ../store.kg --file "$here/router-story/story.md" > "$here/router-story/story.txt"
  "$cairn" story --db ../store.kg --file "$here/router-story/story.md" --json > "$here/router-story/story.json"
}

record_older_index() {
  start older-index
  mkdir .git
  "$cairn" build --workspace . --db ../store.kg > /dev/null
  cp ../store.kg "$here/older-index/store.kg"
}

record_commands
record_links
record_router_story
record_older_index
