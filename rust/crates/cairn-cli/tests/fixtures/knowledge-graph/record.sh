#!/usr/bin/env bash
# Usage: record.sh --check|--record [CAIRN_BINARY [SCRATCH_DIR]]
# --check writes nothing here. Without a binary the Baseline is built from git.
# Never pass a changed build.
set -euo pipefail

usage() { echo "usage: record.sh --check|--record [CAIRN_BINARY [SCRATCH_DIR]]" >&2; exit 2; }
[ $# -ge 1 ] && [ $# -le 3 ] || usage
mode="$1"
[ "$mode" = --check ] || [ "$mode" = --record ] || usage
here="$(cd "$(dirname "$0")" && pwd -P)"
repo_root="$(git -C "$here" rev-parse --show-toplevel)"
baseline=cf57e71f
given="${2:-}"
[ -z "$given" ] || given="$(cd "$(dirname "$given")" && pwd -P)/$(basename "$given")"
scratch="${3:-${TMPDIR:-/tmp}}"
mkdir -p "$scratch"
root="$(mktemp -d "$(cd "$scratch" && pwd -P)/record.XXXXXX")"
server=
stop_server() {
  [ -z "$server" ] || { kill "$server" 2>/dev/null || true; wait "$server" 2>/dev/null || true; }
  server=
}
cleanup() {
  stop_server
  rm -rf "$root"
}
trap cleanup EXIT

cairn="$root/cairn"
if [ -n "$given" ]; then
  cp "$given" "$cairn"
else
  mkdir "$root/source"
  git -C "$repo_root" archive "$baseline" | tar -x -C "$root/source"
  # A profile of its own, because "release" would replace the binary of this tree.
  CARGO_TARGET_DIR="$repo_root/rust/target" cargo build \
    --config "profile.fixture-baseline.inherits='release'" --profile fixture-baseline \
    --manifest-path "$root/source/Cargo.toml" -p cairn-cli >&2
  cp "$repo_root/rust/target/fixture-baseline/cairn" "$cairn"
  rm -rf "$repo_root/rust/target/fixture-baseline"
fi
version="$("$cairn" --version)"
[ "$version" = "cairn 0.28.0" ] || { echo "not the Baseline: $version" >&2; exit 1; }
# A changed build can still carry the Baseline's version.
if [ "$mode" = --record ] && "$cairn" knowledge suggest --help > /dev/null 2>&1; then
  echo "not the Baseline: it has knowledge suggest" >&2
  exit 1
fi

for name in $(compgen -e); do
  case "$name" in CAIRN_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash
export COLUMNS=300 LC_ALL=en_US.UTF-8 TZ=UTC NO_PROXY=127.0.0.1

# A workspace with its own home: <DIR>/repo, <DIR>/docs, <DIR>/.knowledge.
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

store_db() { find "$dir/home" -name .kg | head -n 1; }

mask() {
  sed -E -e "s#$dir_pattern#<DIR>#g" \
    -e 's#<DIR>/home/[0-9a-f]{16}#<DIR>/home/<STORE>#g' \
    -e 's#[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|\+00:00)?#<TIME>#g' \
    -e 's#[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}(:[0-9]{2})?( UTC)?#<TIME>#g' \
    -e 's#("(created_at|ts|updated_at)": *)[0-9]+(\.[0-9]+)?#\1"<TIME>"#g' \
    -e 's#(memory/[a-z]+/[a-z0-9-]*recorded-here)-[0-9a-f]{6}#\1-<ID>#g' \
    -e 's#(_tasks/|task complete |"task_id": *"|[Tt]ask )[0-9a-f]{12}#\1<TASK>#g' \
    -e 's#127\.0\.0\.1:[0-9]+#127.0.0.1:<PORT>#g' \
    -e 's#(^| |\()[0-9]+(\.[0-9]+)? ?m?s([^[:alnum:]]|$)#\1<SECONDS>\3#g'
}

unmask_bundle() {
  local file
  grep -rl '<DIR>' "$dir/.knowledge" | while read -r file; do
    sed -e "s#<DIR>#$dir#g" "$file" > "$dir/page" && cp "$dir/page" "$file"
  done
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

save() { jq -s . "$1" > "$2"; }

rows() {
  sqlite3 -json "$1" "$2" | jq -s '.[0] // []'
}

# Every file below a folder, masked, as [{path, content}]; a binary file as hex.
snapshot() {
  local folder="$1" file path
  : > "$dir/snapshot"
  if [ -d "$folder" ]; then
    (cd "$folder" && find . -type f ! -name .okf.lock ! -name log.md | LC_ALL=C sort) > "$dir/files"
    while read -r file; do
      path="$(printf '%s' "${file#./}" | mask)"
      mask < "$folder/$file" > "$dir/content"
      jq -n --arg path "$path" --rawfile content "$dir/content" \
        '{path: ($path | sub("_tasks/[0-9a-f]{12}"; "_tasks/<TASK>")),
          content: ($content | gsub("task complete [0-9a-f]{12}"; "task complete <TASK>"))}' >> "$dir/snapshot"
    done < "$dir/files"
  fi
  jq -s 'sort_by([.path, .content])' "$dir/snapshot"
}

# Writes baseline.kg and bundle/ into the folder named.
build() {
  local out="$1"
  mkdir -p "$out"
  enter "build-$2"
  cp -R "$here/entries/." .knowledge
  "$cairn" index --workspace "$dir" > /dev/null
  "$cairn" wiki import "$dir/docs/linked" > /dev/null
  "$cairn" knowledge ingest --dir "$dir/docs/typed" --ingest > /dev/null
  "$cairn" knowledge rebuild > /dev/null
  "$cairn" knowledge embed > /dev/null
  "$cairn" memory embed > /dev/null
  "$cairn" checkpoint > /dev/null
  cp "$(store_db)" "$out/baseline.kg"
  rm -rf "$out/bundle"
  mkdir "$out/bundle"
  cp -R .knowledge/. "$out/bundle/"
  rm -f "$out/bundle/.okf.lock" "$out/bundle/log.md"
  grep -rl -e "$dir" "$out/bundle" | while read -r page; do
    sed -E "s#$dir_pattern#<DIR>#g" "$page" > "$dir/page" && cp "$dir/page" "$page"
  done
}

# A fresh copy of the recorded store and bundle.
copy_of() {
  enter "$1"
  cp "$from/baseline.kg" index.kg
  cp -R "$from/bundle/." .knowledge
  unmask_bundle
  db="$dir/index.kg"
}

# A workspace with an indexed project and an empty knowledge folder.
empty_project() {
  enter "$1"
  "$cairn" index --workspace "$dir" > /dev/null
  db="$(store_db)"
}

answer_impact() {
  local symbol
  copy_of "$tag-impact"
  : > "$dir/cases"
  for symbol in send_receipt format_amount notify_customer no_such_symbol; do
    run "$dir/cases" impact "$symbol" --db "$db"
    run "$dir/cases" impact "$symbol" --json --db "$db"
  done
  save "$dir/cases" "$out/impact.json"
}

start_server() {
  local tries=0
  port=$((20000 + RANDOM % 20000))
  "$cairn" serve run --db "$db" --port "$port" > "$dir/serve.log" 2>&1 &
  server=$!
  until curl -s -o /dev/null "http://127.0.0.1:$port/healthz"; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$server" || { cat "$dir/serve.log" >&2; exit 1; }
    sleep 0.1
  done
}

mcp_post() {
  curl -sS -D "$dir/headers" -H 'Content-Type: application/json' \
    -H 'Accept: application/json, text/event-stream' ${session:+-H "mcp-session-id: $session"} \
    -d "$1" "http://127.0.0.1:$port/mcp"
}

mcp() {
  mcp_post "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\",\"params\":$2}" | sed -n 's/^data: {/{/p'
}

answer_mcp() {
  local symbol tool arguments
  copy_of "$tag-mcp"
  start_server
  session=
  mcp initialize '{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"0"}}' > /dev/null
  session="$(tr -d '\r' < "$dir/headers" | sed -n 's/^mcp-session-id: //p')"
  mcp_post '{"jsonrpc":"2.0","method":"notifications/initialized"}' > /dev/null
  mcp tools/list '{}' | jq '.result.tools | sort_by(.name) | map({name, description, inputSchema})' > "$dir/tools"
  : > "$dir/calls"
  for symbol in send_receipt format_amount notify_customer no_such_symbol; do
    for tool in explore impact_analysis; do
      if [ "$tool" = explore ]; then arguments="{\"query\":\"$symbol\"}"; else arguments="{\"name\":\"$symbol\"}"; fi
      mcp tools/call "{\"name\":\"$tool\",\"arguments\":$arguments}" | mask |
        jq --arg tool "$tool" --argjson arguments "$arguments" \
          '{tool: $tool, arguments: $arguments, result: .result.content[0].text, isError: .result.isError}' >> "$dir/calls"
    done
  done
  stop_server
  jq -n --slurpfile tools "$dir/tools" --slurpfile calls "$dir/calls" '{tools: $tools[0], calls: $calls}' > "$out/mcp.json"
}

# search.json is taken without the shared-tag rows, which a document search stops following.
answer_search() {
  local name="$1" query mode scope
  copy_of "$tag-$name"
  [ "$name" != search ] || sqlite3 "$db" "DELETE FROM knowledge_edges WHERE kind = 'derived'"
  : > "$dir/cases"
  for query in 'refund the card' 'cancel an order' 'release the stock' 'uncollected parcels'; do
    for scope in docs memory; do
      for mode in hybrid semantic keyword; do
        run "$dir/cases" search --db "$db" --scope "$scope" --mode "$mode" --json "$query"
      done
      run "$dir/cases" search --db "$db" --scope "$scope" "$query"
    done
  done
  save "$dir/cases" "$out/$name.json"
}

knowledge_ids() {
  (cd "$dir/.knowledge" && find knowledge -name '*.md' | sed 's/\.md$//' | LC_ALL=C sort)
}

answer_graph() {
  local id
  copy_of "$tag-graph"
  : > "$dir/cases"
  run "$dir/cases" knowledge islands --db "$db"
  run "$dir/cases" knowledge islands --json --db "$db"
  run "$dir/cases" knowledge list --json
  for id in $(knowledge_ids) knowledge/spec/no-such-document memory/tribal/stock-goes-back-3f0c1a; do
    run "$dir/cases" knowledge related "$id" --db "$db"
    run "$dir/cases" knowledge related "$id" --json --db "$db"
    run "$dir/cases" knowledge chain "$id" --db "$db"
    run "$dir/cases" knowledge chain "$id" --json --db "$db"
  done
  save "$dir/cases" "$out/graph.json"
}

start_dashboard() {
  local tries=0
  "$cairn" dashboard --db "$db" --port 0 > "$dir/dashboard.log" 2>&1 &
  server=$!
  until url="$(grep -o 'http://127\.0\.0\.1:[0-9]*' "$dir/dashboard.log" | head -n 1)" &&
    [ -n "$url" ] && curl -s -o /dev/null "$url/knowledge"; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$server" || { cat "$dir/dashboard.log" >&2; exit 1; }
    sleep 0.1
  done
}

# The status and the <main> element of each page; the inspect panel is a fragment.
pages() {
  local path status
  : > "$dir/pages"
  for path in "$@"; do
    status="$(curl -s -o "$dir/page.html" -w '%{http_code}' "$url$path")"
    if grep -q '<main' "$dir/page.html"; then
      sed -n '/<main/,/<\/main>/p' "$dir/page.html"
    else
      cat "$dir/page.html"
    fi | mask > "$dir/main.html"
    jq -n --arg path "$path" --argjson status "$status" --rawfile main "$dir/main.html" \
      '{path: $path, status: $status, main: $main}' >> "$dir/pages"
  done
  curl -s "$url/knowledge/graph" | grep -o '<script id="knowledge-graph-data" type="application/json">.*</script>' |
    sed -e 's/^[^>]*>//' -e 's#</script>$##' | mask > "$dir/graph-data"
  jq -n --slurpfile pages "$dir/pages" --slurpfile graph "$dir/graph-data" '{pages: $pages, graph: $graph[0]}'
}

answer_dashboard() {
  local id paths
  copy_of "$tag-dashboard"
  paths="/knowledge /knowledge/graph"
  for id in $(knowledge_ids); do
    paths="$paths /$id /knowledge/graph/inspect?doc=$id"
  done
  paths="$paths /knowledge/graph/inspect?doc=memory/tribal/cancel-in-two-steps-c4d5e6"
  start_dashboard
  pages $paths > "$root/linked.json"
  stop_server

  empty_project "$tag-unlinked"
  "$cairn" knowledge import "$dir/docs/typed" > /dev/null
  start_dashboard
  pages /knowledge /knowledge/graph /knowledge/spec/packing-typed \
    '/knowledge/graph/inspect?doc=knowledge/spec/packing-typed' > "$root/unlinked.json"
  stop_server
  jq -n --slurpfile linked "$root/linked.json" --slurpfile unlinked "$root/unlinked.json" \
    '{with_links: $linked[0], without_links: $unlinked[0]}' > "$out/dashboard.json"
}

# What an import left behind: the knowledge folder and the stored passages.
imported() {
  snapshot "$dir/.knowledge" > "$dir/left"
  jq -n --arg after "$1" --slurpfile files "$dir/left" \
    --argjson passages "$(rows "$db" 'SELECT doc_id, passage_index, model, dim, split_ver, hex(vec) AS vec FROM document_embeddings ORDER BY doc_id, passage_index, model')" \
    '{after: $after, files: $files[0], document_embeddings: $passages}' >> "$dir/states"
}

# Starts the next project of an import answer, keeping what the last one recorded.
next_project() {
  empty_project "$tag-$1"
  : > "$dir/cases"
  : > "$dir/states"
}

keep_project() {
  cat "$dir/cases" >> "$root/all-cases"
  cat "$dir/states" >> "$root/all-states"
}

collect_start() {
  : > "$root/all-cases"
  : > "$root/all-states"
}

collect_save() {
  jq -n --slurpfile cases "$root/all-cases" --slurpfile states "$root/all-states" \
    '{cases: $cases, states: $states}' > "$1"
}

answer_import_pages() {
  collect_start
  next_project pages
  run "$dir/cases" wiki import "$dir/docs/plain" --dry-run
  imported dry-run
  run "$dir/cases" wiki import "$dir/docs/plain"
  imported first
  run "$dir/cases" wiki import "$dir/docs/plain"
  imported again
  mkdir "$dir/nothing"
  run "$dir/cases" wiki import "$dir/nothing"
  run "$dir/cases" wiki import "$dir/no-such-folder"
  keep_project
  next_project pages-unredacted
  run "$dir/cases" wiki import "$dir/docs/plain" --no-redact
  imported no-redact
  keep_project
  collect_save "$out/import-pages.json"
}

answer_import_typed() {
  collect_start
  next_project typed
  run "$dir/cases" knowledge import "$dir/docs/typed"
  imported defaults
  run "$dir/cases" knowledge import "$dir/docs/typed"
  imported again
  run "$dir/cases" knowledge import "$dir/no-such-folder"
  keep_project
  next_project typed-options
  run "$dir/cases" knowledge import "$dir/docs/typed" --type decision --tags parcels,counter --affects repo
  imported type-tags-affects
  keep_project
  collect_save "$out/import-typed.json"
}

staged() {
  local name="$1"
  shift
  next_project "ingest-$name"
  mkdir -p "$dir/shelf/docs"
  cp -R "$dir/docs/typed/." "$dir/shelf/docs"
  run "$dir/cases" knowledge ingest "$@"
  imported "$name"
  snapshot "$dir/.cairn/ingest-outbox" > "$dir/outbox-default"
  snapshot "$dir/outbox" > "$dir/outbox-named"
  jq -n --arg after "$name outbox" --slurpfile a "$dir/outbox-default" --slurpfile b "$dir/outbox-named" \
    '{after: $after, default_outbox: $a[0], named_outbox: $b[0]}' >> "$dir/states"
}

answer_ingest() {
  collect_start
  # Relative paths, as each project has its own <DIR>.
  staged dir --dir docs/typed; keep_project
  staged include-drafts --dir docs/typed --include-drafts; keep_project
  staged file --file docs/typed/packing.md; keep_project
  staged repo --repo shelf; keep_project
  staged outbox --dir docs/typed --outbox outbox; keep_project
  staged ingest --dir docs/typed --ingest
  run "$dir/cases" knowledge ingest --dir docs/typed --ingest
  imported ingest-again
  keep_project
  staged ingest-drafts --dir docs/typed --ingest --include-drafts; keep_project
  staged nothing; keep_project
  collect_save "$out/ingest.json"
}

# One record per command: its usage line, arguments and options with defaults.
describe_command() {
  "$cairn" "$@" -h > "$dir/help"
  jq -R -s --arg command "$*" '
    reduce split("\n")[] as $line ({command: $command, usage: null, arguments: [], options: [], section: null};
      if ($line | startswith("Usage: ")) then .usage = ($line | ltrimstr("Usage: "))
      elif ($line | test("^[A-Z][A-Za-z ]*:$")) then .section = $line
      elif .section == "Arguments:" and ($line | test("^\\s+[<\\[]")) then
        .arguments += [$line | capture("^\\s+(?<name>\\[[^\\]]+\\](\\.\\.\\.)?|<[^>]+>(\\.\\.\\.)?)").name]
      elif .section == "Options:" and ($line | test("^\\s+(-\\w, )?--|^\\s+-\\w ")) then
        .options += [($line | capture("^\\s+(-(?<short>\\w)(, )?)?(--(?<long>[a-z0-9-]+))?( (?<value><[^>]+>(\\.\\.\\.)?|\\[<[^>]+>\\]))?"))
          + {default: ([$line | capture("\\[default: (?<v>[^\\]]*)\\]").v] | first),
             possible_values: ([$line | capture("\\[possible values: (?<v>[^\\]]*)\\]").v] | first)}]
      else . end)
    | del(.section)' "$dir/help" >> "$dir/commands"
}

walk_commands() {
  local sub
  describe_command "$@"
  grep -q '^Usage: .*COMMAND' "$dir/help" || return 0
  # The top help groups its commands under its own headings.
  for sub in $(awk '/^(Options|Arguments):$/{f=0;next} /^[A-Z][^:]*:?$/{f=1;next} f && /^  [a-z]/{print $1}' "$dir/help"); do
    [ "$sub" = help ] || walk_commands "$@" "$sub"
  done
}

answer_options() {
  enter "$tag-options"
  : > "$dir/commands"
  walk_commands
  save "$dir/commands" "$out/options.json"
}

# Exit code and, for JSON output, the key paths of one call.
shape() {
  local code=0
  "$cairn" "$@" > "$dir/stdout" 2> /dev/null < /dev/null || code=$?
  printf '%s\n' "$@" | mask | jq -R . | jq -s . > "$dir/args"
  jq -R -s --argjson exit "$code" --slurpfile args "$dir/args" \
    '{args: $args[0], exit: $exit,
      keys: (try (fromjson | [paths | map(if type == "number" then "[]" else . end) | join(".")] | unique)
             catch null)}' "$dir/stdout" >> "$dir/cases"
}

recorded_id() {
  (cd "$dir/.knowledge" && ls memory/*/"$1"*.md | head -n 1 | sed 's/\.md$//')
}

# The calls run in this order on one copy, so a later one sees what an earlier one changed.
answer_shapes() {
  local db_flag page=wiki/documents/returns spec=knowledge/spec/store-hours id
  copy_of "$tag-shapes"
  db_flag="--db $db"
  : > "$dir/cases"
  shape knowledge list --json
  shape knowledge related knowledge/spec/refund-policy --json $db_flag
  shape knowledge chain knowledge/spec/cancel-window --json $db_flag
  shape knowledge islands --json $db_flag
  shape knowledge related knowledge/spec/no-such-document $db_flag
  shape knowledge impact refund $db_flag
  shape knowledge rebuild $db_flag
  shape knowledge embed $db_flag
  shape impact refund_card --json $db_flag
  shape impact refund_card $db_flag
  shape impact no_such_symbol $db_flag
  shape search refund --scope docs --json $db_flag
  shape knowledge add --title "Shape note" --body "A note."
  shape knowledge status "$spec" archived
  shape knowledge status "$spec" wrong-status
  shape knowledge remove "$spec" $db_flag
  shape knowledge remove "$spec" $db_flag
  shape knowledge workflow add --title "Shape steps" --step "One::First"
  shape knowledge workflow trace "Cancel an order" --json
  shape knowledge workflow sync --all --dry-run $db_flag
  shape knowledge import
  shape knowledge export --out "$dir/export"
  shape wiki status
  shape wiki show "$page" $db_flag
  shape wiki remove "$page" $db_flag
  shape wiki remove "$page" $db_flag
  shape memory record decision "Recorded here" --body "A note." --resource shop/stock.py --confidence 0.95 $db_flag
  shape memory list $db_flag
  shape memory stats
  shape memory timeline refund_card
  shape memory digest $db_flag
  shape memory review $db_flag
  shape memory review --keep memory/pending/no-refund-before-the-release-2c7f31 $db_flag
  shape memory batch-critic $db_flag
  shape memory promote memory/tribal/order-numbers-are-never-reused-5d2e90 $db_flag
  shape memory demote memory/tribal/refunds-go-to-the-first-card-a01b77 $db_flag
  id="$(recorded_id recorded-here)"
  shape memory evolve "$id" --body "A longer note." $db_flag
  shape memory forget memory/tribal/no-such-memory $db_flag
  shape memory purge --dry-run $db_flag
  shape memory consolidate $db_flag
  shape memory embed $db_flag
  shape validate
  shape validate-paths $db_flag
  shape verify knowledge/spec/refund-policy $db_flag
  shape status $db_flag
  shape sync --workspace "$dir" $db_flag
  shape update --file repo/shop/stock.py $db_flag
  shape index --workspace "$dir" $db_flag
  save "$dir/cases" "$out/shapes.json"
}

# Answers over the recorded store and bundle of the first folder, written under the second.
replay() {
  local from="$1" out="$2/answers" tag="$3"
  mkdir -p "$out"
  answer_impact
  answer_mcp
  answer_search search
  answer_search search-derived
  answer_graph
  answer_dashboard
  answer_import_pages
  answer_import_typed
  answer_ingest
  answer_options
  answer_shapes
}

bundle_of() {
  enter "bundle-$2"
  snapshot "$1/bundle"
}

# Every answer file of the second folder equals the recorded one.
same_answers() {
  local file name failed=0
  for file in "$here"/answers/*.json "$1"/answers/*.json; do
    name="$(basename "$file")"
    diff -u "$here/answers/$name" "$1/answers/$name" >&2 || failed=1
  done
  return "$failed"
}

if [ "$mode" = --record ]; then
  build "$here" recorded
  rm -rf "$here/answers"
  replay "$here" "$here" recorded
else
  build "$root/fresh" fresh
  bundle_of "$here" kept > "$root/bundle.kept"
  bundle_of "$root/fresh" made > "$root/bundle.made"
  diff -u "$root/bundle.kept" "$root/bundle.made" >&2
  replay "$root/fresh" "$root/fresh" fresh
  replay "$here" "$root/kept" kept
  same_answers "$root/fresh"
  same_answers "$root/kept"
  echo "no difference"
fi
