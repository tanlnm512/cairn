#!/usr/bin/env bash
# Usage: record.sh CAIRN_BINARY SCRATCH_DIR [--record]
# Without --record nothing here is written. Pass the released binary, never a changed build.
set -euo pipefail

usage() { echo "usage: record.sh CAIRN_BINARY SCRATCH_DIR [--record]" >&2; exit 2; }
[ $# -eq 2 ] || { [ $# -eq 3 ] && [ "$3" = --record ]; } || usage
cairn="$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"
here="$(cd "$(dirname "$0")" && pwd -P)"
mkdir -p "$2"
root="$(mktemp -d "$(cd "$2" && pwd -P)/record.XXXXXX")"
server=
cleanup() {
  [ -z "$server" ] || kill "$server" 2>/dev/null || true
  rm -rf "$root"
}
trap cleanup EXIT

for name in $(compgen -e); do
  case "$name" in CAIRN_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash
export COLUMNS=300 LC_ALL=en_US.UTF-8 TZ=UTC

# A workspace with its own home: <DIR>/repo, <DIR>/docs, <DIR>/.knowledge and <DIR>/index.kg.
enter() {
  dir="$root/$1"
  # The path as a literal in a `sed -E` pattern.
  dir_pattern="$(printf '%s' "$dir" | sed -e 's/[][\\.*^$+?(){}|#]/\\&/g')"
  mkdir -p "$dir/home" "$dir/repo/.git" "$dir/.knowledge"
  cp -R "$here/project/." "$dir/repo"
  cp -R "$here/docs" "$dir/docs"
  export HOME="$dir/home" CAIRN_HOME="$dir/home" CAIRN_KNOWLEDGE="$dir/.knowledge"
  cd "$dir"
}

mask() {
  sed -E -e "s#$dir_pattern#<DIR>#g" \
    -e 's#<DIR>/home/[0-9a-f]{16}#<DIR>/home/<STORE>#g' \
    -e 's#(archive-before-delete)-[0-9a-f]{6}#\1-<ID>#g' \
    -e 's#[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|\+00:00)?#<TIME>#g' \
    -e 's#(^| )[0-9]+(\.[0-9]+)?s([^[:alnum:]]|$)#\1<SECONDS>\3#g'
}

# Appends one case to the file named first; JSON output is stored parsed.
run() {
  local list="$1" code=0
  shift
  "$cairn" "$@" > "$dir/stdout" 2> "$dir/stderr" < /dev/null || code=$?
  mask < "$dir/stdout" > "$dir/stdout.masked"
  mask < "$dir/stderr" > "$dir/stderr.masked"
  printf '%s\n' "$@" | mask | jq -R . | jq -s . > "$dir/args"
  jq -n --argjson exit "$code" --slurpfile args "$dir/args" \
    --rawfile stdout "$dir/stdout.masked" --rawfile stderr "$dir/stderr.masked" \
    '{args: $args[0], exit: $exit}
     + (try {json: ($stdout | fromjson)} catch {stdout: $stdout})
     + {stderr: $stderr}' >> "$list"
}

save() {
  jq -s . "$1" > "$2"
}

rows() {
  sqlite3 -json "$dir/index.kg" "$1" | jq -s '.[0] // []'
}

vectors() {
  jq -n \
    --argjson documents "$(rows 'SELECT doc_id, passage_index, model, dim, split_ver, hex(vec) AS vec FROM document_embeddings ORDER BY doc_id, passage_index, model')" \
    --argjson knowledge "$(rows 'SELECT doc_id, chunk_index, model, dim, chunk, hex(vec) AS vec FROM knowledge_embeddings ORDER BY doc_id, chunk_index, model')" \
    --argjson memory "$(rows 'SELECT doc_id, chunk_index, model, dim, chunk, hex(vec) AS vec FROM memory_embeddings ORDER BY doc_id, chunk_index, model')" \
    '{document_embeddings: $documents, knowledge_embeddings: $knowledge, memory_embeddings: $memory}'
}

mcp_post() {
  curl -sS -D "$dir/headers" -H 'Content-Type: application/json' \
    -H 'Accept: application/json, text/event-stream' ${session:+-H "mcp-session-id: $session"} \
    -d "$1" "http://127.0.0.1:$port/mcp"
}

mcp() {
  mcp_post "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\",\"params\":$2}" | sed -n 's/^data: {/{/p'
}

# The agent searches that the index keeps as recorded activity.
agent_session() {
  local out="$1" arguments
  port=$((20000 + RANDOM % 20000))
  "$cairn" serve run --db "$dir/index.kg" --port "$port" > "$dir/serve.log" 2>&1 &
  server=$!
  local tries=0
  until curl -s -o /dev/null "http://127.0.0.1:$port/healthz"; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$server" || { cat "$dir/serve.log" >&2; exit 1; }
    sleep 0.1
  done
  session=
  mcp initialize '{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"0"}}' > /dev/null
  session="$(tr -d '\r' < "$dir/headers" | sed -n 's/^mcp-session-id: //p')"
  mcp_post '{"jsonrpc":"2.0","method":"notifications/initialized"}' > /dev/null
  : > "$dir/mcp"
  for arguments in \
    '{"query":"delete article","scope":"code"}' \
    '{"query":"delete_article","scope":"code","mode":"keyword"}' \
    '{"query":"delete article"}' \
    '{"query":"removing drafts nobody edits","scope":"docs","mode":"semantic"}' \
    '{"query":"cached article pages","scope":"memory"}'; do
    mcp tools/call "{\"name\":\"search\",\"arguments\":$arguments}" |
      jq --argjson arguments "$arguments" '{arguments: $arguments, result: .result.content[0].text, isError: .result.isError}' >> "$dir/mcp"
  done
  mcp tools/call '{"name":"explore","arguments":{"query":"delete article"}}' > /dev/null
  mcp tools/list '{}' | jq '.result.tools[] | select(.name == "search") | {name, description, inputSchema}' > "$dir/tool"
  jq -n --slurpfile tool "$dir/tool" --slurpfile calls "$dir/mcp" '{search_tool: $tool[0], calls: $calls}' > "$out"
  kill "$server"
  wait "$server" 2>/dev/null || true
  server=
}

# Writes baseline.kg, bundle/ and the answers about making them into the folder named.
build() {
  local out="$1"
  mkdir -p "$out/answers"
  enter build
  cp -R "$here/bundle/knowledge" "$here/bundle/memory" .knowledge
  local db="$dir/index.kg"
  "$cairn" index --workspace "$dir" --db "$db" > /dev/null

  : > "$dir/separate"
  run "$dir/separate" wiki import "$dir/docs" --db "$db"
  run "$dir/separate" knowledge embed --db "$db"
  run "$dir/separate" memory embed --db "$db"
  vectors > "$dir/vectors.before"

  # The new memory goes into a copy, so that the bundle of the fixture stays as written.
  "$cairn" checkpoint --db "$db" > /dev/null
  mkdir "$dir/before" && cp -R "$db" "$dir/.knowledge" "$dir/before/"
  run "$dir/separate" memory record decision "Archive before delete" \
    --body "Copy an article into the archive before you remove it." --db "$db"
  # A recorded draft has no vector yet; evolving it saves one.
  run "$dir/separate" memory evolve --db "$db" \
    "$(cd .knowledge && ls memory/drafts/archive-before-delete-*.md | sed 's/\.md$//')"
  run "$dir/separate" search --db "$db" --scope memory --mode semantic --json "keep a copy before removing"
  vectors > "$dir/vectors.after"
  save "$dir/separate" "$out/answers/embed.json"
  jq -n --slurpfile separate "$dir/vectors.before" --slurpfile saved "$dir/vectors.after" \
    '{after_import_and_embed: $separate[0], after_saving_a_memory: $saved[0]}' > "$dir/vectors.json"
  mask < "$dir/vectors.json" > "$out/answers/vectors.json"
  rm -rf "$db" "$db-wal" "$db-shm" .knowledge
  cp -R "$dir/before/index.kg" "$dir/before/.knowledge" "$dir/"

  "$cairn" embed --db "$db" > /dev/null 2>&1

  # A sync that cannot reach its server leaves an embedding debt in the usage events.
  printf '\n\ndef count_comments(store):\n    return len(store.comments)\n' >> repo/shop/store.py
  CAIRN_EMBED_BACKEND=server CAIRN_EMBED_BASE_URL=http://127.0.0.1:9 \
    "$cairn" sync --workspace "$dir" --db "$db" > /dev/null 2>&1
  cp "$here/project/shop/store.py" repo/shop/store.py
  "$cairn" index --workspace "$dir" --db "$db" > /dev/null
  "$cairn" embed --db "$db" > /dev/null 2>&1

  agent_session "$out/answers/mcp.json"
  mask < "$out/answers/mcp.json" > "$dir/mcp.masked" && cp "$dir/mcp.masked" "$out/answers/mcp.json"
  "$cairn" checkpoint --db "$db" > /dev/null

  cp "$db" "$out/baseline.kg"
  mkdir -p "$out/bundle"
  rm -rf "$out/bundle/wiki" "$out/bundle/log.md"
  cp -R .knowledge/. "$out/bundle/"
  rm -f "$out/bundle/.okf.lock"
  find "$out/bundle/wiki" -name '*.md' | while read -r page; do
    sed -E "s#$dir_pattern#<DIR>#g" "$page" > "$dir/page" && cp "$dir/page" "$page"
  done
}

# Answers over the recorded index and bundle of the first folder, written under the second.
replay() {
  local from="$1" out="$2/answers" query mode
  mkdir -p "$out"
  enter "replay-$3"
  cp "$from/baseline.kg" index.kg
  cp -R "$from/bundle/." .knowledge
  local db="$dir/index.kg"

  # Before any search, which would add to the recorded activity.
  : > "$dir/activity"
  run "$dir/activity" metrics --db "$db" --quality --json
  run "$dir/activity" metrics --db "$db" --builds --json
  jq -n --slurpfile cases "$dir/activity" \
    --argjson events "$(rows 'SELECT name, count(*) AS count FROM events GROUP BY name ORDER BY name')" \
    --argjson stored "$(rows "SELECT (SELECT count(*) FROM embeddings) AS code, (SELECT count(*) FROM embeddings_mv) AS code_multi, (SELECT count(*) FROM knowledge_embeddings) AS knowledge, (SELECT count(*) FROM memory_embeddings) AS memory, (SELECT count(*) FROM document_embeddings) AS documents")" \
    '{cases: $cases, events: $events, vectors: $stored[0]}
     | walk(if type == "object" and has("duration_s") then .duration_s = "<SECONDS>" else . end)' > "$out/activity.json"

  : > "$dir/code"
  for query in delete article publish deleteArticle delete_article parseHTTPRequest \
    ArticleService.delete_article ArticleClient.deleteArticle 'delete*' '*Article' '*_article*' \
    'delete article' 'parse http request' 'удалить черновик'; do
    for mode in keyword hybrid; do
      run "$dir/code" search --db "$db" --scope code --mode "$mode" --limit 100 --json "$query"
    done
  done
  save "$dir/code" "$out/code.json"

  : > "$dir/knowledge"
  for query in 'removing drafts nobody edits' 'who may publish a draft' 'cached article pages'; do
    for mode in hybrid semantic keyword; do
      for scope in docs memory; do
        run "$dir/knowledge" search --db "$db" --scope "$scope" --mode "$mode" --json "$query"
        run "$dir/knowledge" search --db "$db" --scope "$scope" --mode "$mode" --limit 3 --json "$query"
      done
      run "$dir/knowledge" search --db "$db" --scope docs --mode "$mode" --threshold 0.0 --json "$query"
      run "$dir/knowledge" search --db "$db" --scope docs --mode "$mode" --threshold 0.45 --json "$query"
    done
    run "$dir/knowledge" search --db "$db" --scope docs "$query"
    run "$dir/knowledge" search --db "$db" --scope memory "$query"
  done
  save "$dir/knowledge" "$out/knowledge.json"

  : > "$dir/all"
  for query in 'delete article' delete_article 'removing drafts nobody edits' 'cached article pages'; do
    for mode in hybrid semantic keyword; do
      run "$dir/all" search --db "$db" --mode "$mode" --limit 100 --json "$query"
    done
    run "$dir/all" search --db "$db" "$query"
  done
  save "$dir/all" "$out/all.json"

  : > "$dir/help"
  run "$dir/help" search --help
  save "$dir/help" "$out/help.json"
}

# Every answer file of the second folder equals the recorded one.
same() {
  local file failed=0
  for file in "$2"/answers/*.json; do
    diff -u "$1/answers/$(basename "$file")" "$file" >&2 || failed=1
  done
  return "$failed"
}

if [ "${3:-}" = --record ]; then
  build "$here"
  replay "$here" "$here" recorded
else
  build "$root/fresh"
  replay "$root/fresh" "$root/fresh" fresh
  replay "$here" "$root/kept" kept
  same "$here" "$root/fresh"
  same "$here" "$root/kept"
  echo "same answers"
fi
