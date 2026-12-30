#!/usr/bin/env bash
# Usage: record.sh --check|--record [CAIRN_BINARY [SCRATCH_DIR]]
#        record.sh --binary OUT
# --check writes nothing here. Without a binary the Baseline is built from git.
# Never pass a changed build.
set -euo pipefail

usage() {
  echo "usage: record.sh --check|--record [CAIRN_BINARY [SCRATCH_DIR]] | --binary OUT" >&2
  exit 2
}
[ $# -ge 1 ] && [ $# -le 3 ] || usage
mode="$1"
case "$mode" in
  --check | --record) ;;
  --binary) [ $# -eq 2 ] || usage ;;
  *) usage ;;
esac
absolute() { echo "$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"; }
here="$(cd "$(dirname "$0")" && pwd -P)"
repo_root="$(git -C "$here" rev-parse --show-toplevel)"
baseline=74209c94
given="${2:-}"
[ -z "$given" ] || given="$(absolute "$given")"
scratch="${TMPDIR:-/tmp}"
[ "$mode" = --binary ] || scratch="${3:-$scratch}"
mkdir -p "$scratch"
root="$(mktemp -d "$(cd "$scratch" && pwd -P)/record.XXXXXX")"
server=
stop_server() {
  [ -z "$server" ] || {
    kill "$server" 2>/dev/null || true
    wait "$server" 2>/dev/null || true
  }
  server=
}
cleanup() {
  stop_server
  rm -rf "$root"
}
trap cleanup EXIT

build_baseline() {
  mkdir "$root/source"
  git -C "$repo_root" archive "$baseline" | tar -x -C "$root/source"
  # A profile of its own, because "release" would replace the binary of this tree.
  CARGO_TARGET_DIR="$repo_root/rust/target" cargo build \
    --config "profile.fixture-baseline.inherits='release'" --profile fixture-baseline \
    --manifest-path "$root/source/Cargo.toml" -p cairn-cli >&2
  cp "$repo_root/rust/target/fixture-baseline/cairn" "$1"
  rm -rf "$repo_root/rust/target/fixture-baseline"
}

if [ "$mode" = --binary ]; then
  build_baseline "$given"
  exit 0
fi

cairn="$root/cairn"
if [ -n "$given" ]; then
  cp "$given" "$cairn"
else
  build_baseline "$cairn"
fi
version="$("$cairn" --version)"
[ "$version" = "cairn 0.29.0" ] || { echo "not the Baseline: $version" >&2; exit 1; }
# A changed build can still carry the Baseline's version.
if [ "$mode" = --record ] && ! "$cairn" dataflow --help > /dev/null 2>&1; then
  echo "not the Baseline: it has no dataflow command" >&2
  exit 1
fi

for name in $(compgen -e); do
  case "$name" in CAIRN_* | XDG_* | GIT_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash COLUMNS=300 LC_ALL=en_US.UTF-8 TZ=UTC NO_PROXY=127.0.0.1
export GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null
export GIT_AUTHOR_NAME=fixture GIT_AUTHOR_EMAIL=fixture@example.invalid GIT_AUTHOR_DATE=2026-03-01T00:00:00Z
export GIT_COMMITTER_NAME=fixture GIT_COMMITTER_EMAIL=fixture@example.invalid GIT_COMMITTER_DATE=2026-03-01T00:00:00Z

# No agent client of this machine is on the path, and the stand-in agent only when asked.
tools_path=/usr/bin:/bin
agent_path="$root/agent:$tools_path"
mkdir "$root/agent"
cat > "$root/agent/claude" <<'AGENT'
#!/bin/sh
printf '%s\n' '{"type":"decision","title":"Capture recorded here","body":"Refunds go to the first card.","confidence":0.8}'
AGENT
chmod +x "$root/agent/claude"

c() { env PATH="$tools_path" "$cairn" "$@"; }

# Random memory suffixes are masked; the ones written by hand are kept.
KNOWN=" $(find "$here/entries" -name '*.md' | sed -nE 's#.*-([0-9a-f]{6})\.md$#\1#p' | tr '\n' ' ')"
export KNOWN

# A workspace with its own home: <DIR>/repo, <DIR>/docs, <DIR>/.knowledge.
enter() {
  dir="$root/$1"
  # The paths as literals in a $(sed -E) pattern.
  dir_pattern="$(printf '%s' "$dir" | sed -e 's/[][\\.*^$+?(){}|#]/\\&/g')"
  root_pattern="$(printf '%s' "$root" | sed -e 's/[][\\.*^$+?(){}|#]/\\&/g')"
  mkdir -p "$dir/home/Library/LaunchAgents" "$dir/repo/.git" "$dir/.knowledge"
  cp -R "$here/project/." "$dir/repo"
  cp -R "$here/docs" "$dir/docs"
  export HOME="$dir/home" CAIRN_HOME="$dir/home" CAIRN_KNOWLEDGE="$dir/.knowledge"
  # A registered daemon on a closed port, so that no probe reaches a running one.
  printf '%s\n' '<plist><dict>' '<key>ProgramArguments</key>' \
    '<array><string>cairn</string><string>serve</string><string>run</string><string>--port</string><string>1</string></array>' \
    '</dict></plist>' > "$HOME/Library/LaunchAgents/dev.cairn.mcp.plist"
  cd "$dir"
}

# Registers the folder and sets db to its store.
register() {
  c init --no-build --workspace "$dir" > /dev/null
  db="$CAIRN_HOME/$(jq -r --arg ws "$dir" '.[$ws]' "$CAIRN_HOME/workspaces.json")/.kg"
}

mask() {
  sed -E -e "s#$dir_pattern#<DIR>#g" -e "s#$root_pattern#<ROOT>#g" \
    -e 's#<DIR>/home/[0-9a-f]{16}#<DIR>/home/<STORE>#g' -e 's#^\./home/[0-9a-f]{16}#./home/<STORE>#' \
    -e 's#[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+(Z|\+00:00)?#<TIME>#g' \
    -e 's#[0-9]{4}-[0-9]{2}-[0-9]{2} [0-9]{2}:[0-9]{2}(:[0-9]{2})?( UTC)?#<TIME>#g' \
    -e "s#$(date -u +%Y-%m-%d)#<TODAY>#g" \
    -e 's#("(created_at|ts|updated_at|mtime|indexed_at|built_at|started_at)": *)[0-9]+(\.[0-9]+)?#\1"<TIME>"#g' \
    -e 's#("([a-z0-9_]*_ms|[a-z0-9_]*_bytes|age_s)": *)[0-9]+(\.[0-9]+)?#\1"<N>"#g' \
    -e 's#(_tasks/|task complete |"task_id": *"|[Tt]ask )[0-9a-f]{12}#\1<TASK>#g' \
    -e 's#127\.0\.0\.1:[0-9]+#127.0.0.1:<PORT>#g' \
    -e 's#mcp-[0-9]+-#mcp-<PID>-#g' -e 's#("invoked_at": *)[0-9]+(\.[0-9]+)?#\1"<TIME>"#g' \
    -e 's#(│ [a-z_]+ +│ +[0-9]+ │ )[0-9]+\.[0-9]+ *#\1<N> #g' \
    -e 's#[0-9]+(\.[0-9]+)? ?(B|KB|MB|GB|KiB|MiB)([^[:alnum:]]|$)#<SIZE>\3#g' \
    -e 's#(^| |\()[0-9]+(\.[0-9]+)? ?m?s([^[:alnum:]]|$)#\1<SECONDS>\3#g' \
    -e 's#last build [^"\\;]* old#last build <AGE> old#g' \
    -e 's#0\.29\.0#<VERSION>#g' |
    perl -pe 's/(?<=[a-z0-9])-([0-9a-f]{6})(?![0-9a-z])/index($ENV{KNOWN}, " $1 ") >= 0 ? "-$1" : "-<ID>"/ge'
}

unmask_bundle() {
  local page
  (grep -rl '<DIR>' "$dir/.knowledge" || true) | while read -r page; do
    sed -e "s#<DIR>#$dir#g" "$page" > "$dir/page" && cp "$dir/page" "$page"
  done
}

# Scores decay with age: moves each entry's time on by the age of the store named.
keep_ages() {
  local moved
  # A copy, because opening a store writes beside it.
  cp "$1" "$root/age.kg"
  # A minute short, so that what a case writes stays the newest.
  moved="$(sqlite3 "$root/age.kg" "SELECT strftime('%s', 'now') - strftime('%s', started_at) - 60 FROM build_runs")"
  MOVED="$moved" find .knowledge -type f -name '*.md' -exec perl -MTime::Piece -pi -e \
    's/^(  at: \x27)([0-9-]+T[0-9:]+)/$1 . gmtime(Time::Piece->strptime($2, "%Y-%m-%dT%H:%M:%S")->epoch + $ENV{MOVED})->strftime("%Y-%m-%dT%H:%M:%S")/e' {} +
}

# Appends one case to the file named first; JSON output is stored parsed.
# STDIN names the input file, AGENT=1 puts the stand-in agent on the path.
run() {
  local list="$1" code=0 path="$tools_path"
  shift
  [ -z "${AGENT:-}" ] || path="$agent_path"
  env PATH="$path" "$cairn" "$@" > "$dir/stdout" 2> "$dir/stderr" < "${STDIN:-/dev/null}" || code=$?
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

# Every file below a folder, masked, as [{path, content}]; locks and logs left out.
snapshot() {
  local folder="$1" file path
  : > "$dir/snapshot"
  if [ -d "$folder" ]; then
    (cd "$folder" && find . -type f ! -name .okf.lock ! -name log.md | LC_ALL=C sort) > "$dir/files"
    while read -r file; do
      path="$(printf '%s' "${file#./}" | mask)"
      mask < "$folder/$file" > "$dir/content"
      jq -n --arg path "$path" --rawfile content "$dir/content" '{path: $path, content: $content}' >> "$dir/snapshot"
    done < "$dir/files"
  fi
  jq -s 'sort_by([.path, .content])' "$dir/snapshot"
}

# What differs between two snapshots.
changes() {
  jq -n --slurpfile before "$1" --slurpfile after "$2" \
    '{written: ($after[0] - $before[0]), removed: ([$before[0][].path] - [$after[0][].path])}'
}

# Writes baseline.kg and bundle/ into the folder named.
build() {
  local out="$1" id
  mkdir -p "$out"
  enter "build-$2"
  cp -R "$here/entries/." .knowledge
  [ "$mode" != --check ] || keep_ages "$here/baseline.kg"
  register
  c index --workspace "$dir" > /dev/null
  c wiki import "$dir/docs/linked" > /dev/null
  c knowledge ingest --dir "$dir/docs/typed" --ingest > /dev/null
  c memory record decision "Promotion recorded here" --body "Card refunds are paid by \`refund_card\`." \
    --resource shop/payments.py --confidence 0.95 > /dev/null
  id="$(recorded_id promotion-recorded-here)"
  c memory promote "$id" > /dev/null
  c knowledge rebuild > /dev/null
  c knowledge embed > /dev/null
  c memory embed > /dev/null
  c dataflow build > /dev/null
  c checkpoint > /dev/null
  cp "$db" "$out/baseline.kg"
  rm -rf "$out/bundle"
  mkdir "$out/bundle"
  cp -R .knowledge/. "$out/bundle/"
  rm -f "$out/bundle/.okf.lock" "$out/bundle/log.md"
  (grep -rl -e "$dir" "$out/bundle" || true) | while read -r page; do
    sed -E "s#$dir_pattern#<DIR>#g" "$page" > "$dir/page" && cp "$dir/page" "$page"
  done
}

recorded_id() {
  (cd "$dir/.knowledge" && ls memory/*/"$1"-*.md | head -n 1 | sed 's/\.md$//')
}

promoted_id() {
  (cd "$dir/.knowledge" && ls compass/promoted-promotion-recorded-here-*.md | sed 's/\.md$//')
}

remove_leftovers() {
  rm -rf .knowledge/_tasks .knowledge/_wiki .knowledge/wiki/pages .knowledge/reports
  find .knowledge/compass -type f ! -name 'promoted-*' -delete
}

# A fresh copy of the recorded store and bundle; "clean" has no leftover file.
copy_of() {
  enter "$1"
  register
  cp "$from/baseline.kg" "$db"
  cp -R "$from/bundle/." .knowledge
  unmask_bundle
  keep_ages "$from/baseline.kg"
  [ "${2:-full}" != clean ] || remove_leftovers
  # The copies have new modification times.
  c sync --workspace "$dir" > /dev/null 2>&1
}

commit_project() {
  rm -rf repo/.git
  git -C repo init -q -b main
  git -C repo add -A
  git -C repo commit -q -m fixture
}

# An unknown command or option; no store is read.
answer_unknown() {
  enter "$tag-unknown"
  : > "$dir/cases"
  run "$dir/cases" nosuch
  run "$dir/cases" nosuch --help
  run "$dir/cases" help nosuch
  run "$dir/cases" --nosuch
  run "$dir/cases" status --nosuch
  run "$dir/cases" search --nosuch refund
  run "$dir/cases" callers save --nosuch
  run "$dir/cases" impact refund_card --nosuch
  run "$dir/cases" wiki nosuch
  run "$dir/cases" knowledge nosuch
  run "$dir/cases" memory list --nosuch
  run "$dir/cases" blast --nosuch
  run "$dir/cases" skill generate shop --nosuch
  run "$dir/cases" metrics --nosuch
  save "$dir/cases" "$out/unknown.json"
}

answer_graph() {
  local symbol
  copy_of "$tag-graph" clean
  : > "$dir/cases"
  for symbol in refund_card release_stock save persist no_such_symbol; do
    run "$dir/cases" def "$symbol"
    run "$dir/cases" callers "$symbol"
    run "$dir/cases" callers "$symbol" --json
    run "$dir/cases" callees "$symbol"
    run "$dir/cases" callees "$symbol" --json
    run "$dir/cases" impact "$symbol"
    run "$dir/cases" impact "$symbol" --json
  done
  run "$dir/cases" def refund_card --json
  run "$dir/cases" path --from cancel_order --to restock
  run "$dir/cases" grep refund_card --json
  run "$dir/cases" deps repo
  run "$dir/cases" deps repo --json
  run "$dir/cases" tree repo
  run "$dir/cases" map --json
  run "$dir/cases" rationale --json
  run "$dir/cases" viz --symbol cancel_order
  commit_project
  printf '\n\ndef audit_refund(order):\n    return refund_card(order)\n' >> repo/shop/payments.py
  sed -e 's/restock(line\["sku"\], line\["count"\])/restock(line["sku"], -line["count"])/' repo/shop/stock.py > "$dir/page"
  cp "$dir/page" repo/shop/stock.py
  c sync --workspace "$dir" > /dev/null 2>&1
  cd repo
  run "$dir/cases" blast
  run "$dir/cases" blast --format json
  cd "$dir"
  save "$dir/cases" "$out/graph.json"
}

answer_stories() {
  local story="As a user I want to cancel an order"
  copy_of "$tag-stories" clean
  : > "$dir/cases"
  run "$dir/cases" story "$story"
  run "$dir/cases" story "$story" --json
  run "$dir/cases" story "an order is cancelled"
  run "$dir/cases" story --recheck --all
  run "$dir/cases" term list
  run "$dir/cases" term list --json
  run "$dir/cases" term add "Reimbursement" --code refund_card --alias payback --meaning "Money back to the card"
  run "$dir/cases" story "As a user I want a reimbursement"
  run "$dir/cases" story "$story" --entry cancel_order --confirm --no-cache
  run "$dir/cases" story "$story"
  run "$dir/cases" story --recheck --all
  run "$dir/cases" term remove "Reimbursement"
  snapshot "$dir/.agents/skills" > "$dir/skills"
  snapshot "$dir/.knowledge" > "$dir/knowledge"
  jq -n --slurpfile cases "$dir/cases" --slurpfile skills "$dir/skills" --slurpfile files "$dir/knowledge" \
    '{cases: $cases, flow_skills: $skills[0], knowledge: $files[0]}' > "$out/stories.json"
}

answer_search() {
  local query scope
  copy_of "$tag-search" clean
  : > "$dir/cases"
  for query in 'refund the card' 'cancel an order' 'release the stock' 'uncollected parcels'; do
    for scope in all docs memory code; do
      run "$dir/cases" search --scope "$scope" --json "$query"
    done
    run "$dir/cases" search "$query"
  done
  save "$dir/cases" "$out/search.json"
}

answer_context() {
  local path
  copy_of "$tag-context" clean
  : > "$dir/cases"
  for path in shop/payments.py shop/stock.py shop/orders.py shop/mailer.py shop/admin/config.py no/such.py; do
    run "$dir/cases" context "$path"
  done
  save "$dir/cases" "$out/context.json"
}

answer_checks() {
  copy_of "$tag-checks" clean
  : > "$dir/cases"
  run "$dir/cases" validate
  run "$dir/cases" validate-paths
  run "$dir/cases" verify knowledge/spec/refund-policy
  run "$dir/cases" verify knowledge/spec/store-hours
  run "$dir/cases" verify memory/tribal/restock-counts-twice-5a1c0e
  save "$dir/cases" "$out/checks.json"
}

# The checks on a folder with leftovers, one badly formed and one naming a missing path.
answer_leftovers() {
  copy_of "$tag-leftovers"
  printf 'no front matter\n' > .knowledge/compass/broken.md
  sed -e 's#^resource: shop$#resource: shop/gone.py#' -e 's#^title: shop$#title: gone#' \
    .knowledge/compass/shop.md > .knowledge/compass/gone.md
  : > "$dir/cases"
  run "$dir/cases" validate
  run "$dir/cases" verify compass/shop
  run "$dir/cases" validate-paths
  run "$dir/cases" knowledge suggest
  run "$dir/cases" knowledge export --out "$dir/export"
  snapshot "$dir/export" > "$dir/exported"
  jq -n --slurpfile cases "$dir/cases" --slurpfile files "$dir/exported" \
    '{cases: $cases, exported: [$files[0][].path]}' > "$out/leftovers.json"
}

# The files of the workspace and its home, without the ones this script writes.
tree_of() {
  (cd "$dir" && find . \( -path ./docs -o -path './repo/.git/objects' \) -prune -o \( -type f -o -type l \) -print) |
    grep -vE '^\./(stdout|stderr|args|cases|files|content|snapshot|before|after|page)(\.masked)?$' |
    mask | LC_ALL=C sort | jq -R . | jq -s .
}

uninstall_case() {
  local name="$1"
  : > "$dir/cases"
  tree_of > "$dir/before"
  run "$dir/cases" uninstall --dry-run
  run "$dir/cases" uninstall --yes
  tree_of > "$dir/after"
  jq -n --arg setup "$name" --slurpfile cases "$dir/cases" --slurpfile before "$dir/before" \
    --slurpfile after "$dir/after" \
    '{setup: $setup, cases: $cases, removed: ($before[0] - $after[0]), kept: $after[0]}' >> "$root/uninstall"
}

installed() {
  # The uninstall of the Baseline does not know this folder and would refuse the whole bundle.
  rm -rf .knowledge/terms
  commit_project
  c install-agents --client claude --scope workspace --git-hooks --yes > /dev/null 2>&1
}

answer_uninstall() {
  : > "$root/uninstall"
  copy_of "$tag-uninstall"
  installed
  uninstall_case "the recorded bundle and an install"
  copy_of "$tag-uninstall-leftovers"
  find .knowledge -type f ! -path '.knowledge/_tasks/*' ! -path '.knowledge/_wiki/*' \
    ! -path '.knowledge/wiki/pages/*' ! -path '.knowledge/reports/*' ! -path '.knowledge/compass/shop.md' -delete
  find .knowledge -depth -type d -empty -delete
  installed
  uninstall_case "leftovers and an install"
  save "$root/uninstall" "$out/uninstall.json"
}

start_server() {
  local tries=0
  port=$((20000 + RANDOM % 20000))
  env PATH="$tools_path" "$cairn" serve run --db "$db" --port "$port" "$@" > "$dir/serve.log" 2>&1 &
  server=$!
  until curl -s -o /dev/null "http://127.0.0.1:$port/healthz"; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$server" || { cat "$dir/serve.log" >&2; exit 1; }
    sleep 0.1
  done
  session=
  mcp initialize '{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"fixture","version":"0"}}' > /dev/null
  session="$(tr -d '\r' < "$dir/headers" | sed -n 's/^mcp-session-id: //p')"
  mcp_post '{"jsonrpc":"2.0","method":"notifications/initialized"}' > /dev/null
}

mcp_post() {
  curl -sS -D "$dir/headers" -H 'Content-Type: application/json' \
    -H 'Accept: application/json, text/event-stream' -H "Authorization: Bearer $(cat "$CAIRN_HOME/mcp-api-key")" \
    ${session:+-H "mcp-session-id: $session"} \
    -d "$1" "http://127.0.0.1:$port/mcp"
}

mcp() {
  mcp_post "{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"$1\",\"params\":$2}" | sed -n 's/^data: {/{/p'
}

# Appends one call of the tool named second to the file named first.
tool() {
  local list="$1" name="$2" arguments="$3"
  mcp tools/call "{\"name\":\"$name\",\"arguments\":$arguments}" | mask |
    jq --arg tool "$name" --argjson arguments "$arguments" \
      '{tool: $tool, arguments: $arguments, result: .result.content[0].text, isError: .result.isError}
       + (if .result.structuredContent then {structured: .result.structuredContent} else {} end)' >> "$list"
}

answer_mcp() {
  local symbol calls unused
  copy_of "$tag-mcp" clean
  start_server
  mcp tools/list '{}' | mask | jq -e '.result.tools | sort_by(.name) | map({name, description, inputSchema})' > "$dir/tools"
  : > "$dir/cases"
  calls="$dir/cases"
  for symbol in refund_card save persist no_such_symbol; do
    tool "$calls" find_definition "{\"name\":\"$symbol\"}"
    tool "$calls" get_callers "{\"name\":\"$symbol\"}"
    tool "$calls" get_callees "{\"name\":\"$symbol\"}"
    tool "$calls" impact_analysis "{\"name\":\"$symbol\"}"
    tool "$calls" explore "{\"query\":\"$symbol\"}"
  done
  tool "$calls" get_callers '{"name":"refund_card","compact":true}'
  tool "$calls" explore '{"query":"cancel an order"}'
  tool "$calls" path '{"from_pattern":"cancel_order","to_pattern":"restock"}'
  tool "$calls" trace_flow '{"entry":"cancel_order"}'
  tool "$calls" trace_flow '{"story":"As a user I want to cancel an order"}'
  tool "$calls" cross_repo_deps '{"repo":"repo"}'
  tool "$calls" repo_map '{}'
  tool "$calls" file_api '{"path":"shop/orders.py"}'
  tool "$calls" visualize_graph '{"symbol":"cancel_order"}'
  tool "$calls" search '{"query":"refund the card"}'
  tool "$calls" search '{"query":"refund the card","scope":"docs"}'
  tool "$calls" wiki_read '{"page":"wiki/documents/returns"}'
  tool "$calls" trace_workflow '{"ref":"cancel-an-order"}'
  tool "$calls" knowledge_add '{"title":"Lockers","body":"A locker keeps one parcel.","doc_type":"spec"}'
  tool "$calls" knowledge_status '{"doc_id":"knowledge/spec/store-hours","new_status":"archived"}'
  tool "$calls" record_memory '{"type":"decision","title":"Agent note recorded here","body":"Stock first."}'
  tool "$calls" record_memory '{"type":"flow","title":"Cancel","body":"As a user I want to cancel an order"}'
  tool "$calls" record_memory '{"type":"path","title":"Where is the refund paid","body":"refund_card","tool":"explore"}'
  unused="$(jq -r --slurpfile calls "$calls" \
    '([.[].name] - [$calls[].tool] - ["get_compass", "generate_flow"]) | join(" ")' "$dir/tools")"
  [ -z "$unused" ] || { echo "no call of: $unused" >&2; exit 1; }
  stop_server
  jq -n --slurpfile tools "$dir/tools" --slurpfile calls "$calls" '{tools: $tools[0], calls: $calls}' > "$out/mcp.json"
}

answer_generate_flow() {
  copy_of "$tag-flow"
  snapshot "$dir/.knowledge" > "$dir/before"
  : > "$dir/cases"
  start_server
  tool "$dir/cases" generate_flow '{"entry":"cancel_order","as_workflow":true}'
  stop_server
  snapshot "$dir/.knowledge" > "$dir/after"
  changes "$dir/before" "$dir/after" > "$dir/written"
  : > "$dir/read-only"
  start_server --read-only
  tool "$dir/read-only" generate_flow '{"entry":"cancel_order","as_workflow":true}'
  tool "$dir/read-only" record_memory '{"type":"decision","title":"Refused","body":"Refused."}'
  stop_server
  jq -n --slurpfile calls "$dir/cases" --slurpfile files "$dir/written" --slurpfile refused "$dir/read-only" \
    '{calls: $calls, files: $files[0], read_only: $refused}' > "$out/generate-flow.json"
}

answer_knowledge() {
  local id
  copy_of "$tag-knowledge" clean
  snapshot "$dir/.knowledge" > "$dir/before"
  : > "$dir/cases"
  run "$dir/cases" knowledge list
  run "$dir/cases" knowledge list --json
  run "$dir/cases" knowledge islands
  run "$dir/cases" knowledge islands --json
  for id in knowledge/spec/refund-policy knowledge/spec/cancel-window wiki/documents/returns; do
    run "$dir/cases" knowledge related "$id"
    run "$dir/cases" knowledge related "$id" --json
    run "$dir/cases" knowledge chain "$id"
    run "$dir/cases" knowledge chain "$id" --json
  done
  run "$dir/cases" knowledge related "$(promoted_id)"
  run "$dir/cases" knowledge impact refund
  run "$dir/cases" knowledge suggest
  run "$dir/cases" knowledge suggest --json
  run "$dir/cases" knowledge review
  run "$dir/cases" knowledge add --title "Parcel note" --body "A parcel waits a week."
  run "$dir/cases" knowledge status knowledge/spec/store-hours archived
  run "$dir/cases" knowledge workflow add --title "Refund steps" --step "Refund::Pay the card back"
  run "$dir/cases" knowledge workflow trace "Cancel an order"
  run "$dir/cases" knowledge workflow trace "Cancel an order" --json
  run "$dir/cases" knowledge workflow sync --all --dry-run
  run "$dir/cases" knowledge workflow sync --all
  run "$dir/cases" knowledge remove knowledge/spec/order-view
  run "$dir/cases" knowledge import "$dir/docs/typed"
  run "$dir/cases" knowledge export --out "$dir/export"
  run "$dir/cases" knowledge ingest --dir docs/typed --ingest
  run "$dir/cases" knowledge rebuild
  run "$dir/cases" knowledge embed
  snapshot "$dir/.knowledge" > "$dir/after"
  changes "$dir/before" "$dir/after" > "$dir/written"
  jq -n --slurpfile cases "$dir/cases" --slurpfile files "$dir/written" \
    '{cases: $cases, files: $files[0]}' > "$out/knowledge.json"
}

answer_memory() {
  local id old
  copy_of "$tag-memory" clean
  old="$(promoted_id)"
  snapshot "$dir/.knowledge" > "$dir/before"
  : > "$dir/cases"
  run "$dir/cases" memory list
  run "$dir/cases" memory stats
  run "$dir/cases" memory timeline refund_card
  run "$dir/cases" memory digest
  run "$dir/cases" memory review
  run "$dir/cases" memory record decision "Note recorded here" --body "Refunds take a day." --resource shop/payments.py --confidence 0.95
  id="$(recorded_id note-recorded-here)"
  run "$dir/cases" memory evolve "$id" --body "Refunds take two days."
  run "$dir/cases" memory review --keep memory/pending/no-refund-before-the-release-2c7f31
  run "$dir/cases" memory demote memory/tribal/refunds-go-to-the-first-card-a01b77
  run "$dir/cases" memory promote memory/tribal/order-numbers-are-never-reused-5d2e90
  run "$dir/cases" memory forget memory/tribal/holiday-refunds-are-slow-9b4c21
  run "$dir/cases" memory forget "$old"
  run "$dir/cases" memory batch-critic
  run "$dir/cases" memory consolidate
  run "$dir/cases" memory purge --dry-run
  run "$dir/cases" memory embed
  snapshot "$dir/.knowledge" > "$dir/after"
  changes "$dir/before" "$dir/after" > "$dir/written"
  jq -n --slurpfile cases "$dir/cases" --slurpfile files "$dir/written" \
    '{cases: $cases, files: $files[0]}' > "$out/memory.json"
}

# Importing, showing and removing documents over an empty knowledge folder.
answer_documents() {
  enter "$tag-documents"
  register
  c index --workspace "$dir" > /dev/null
  : > "$dir/cases"
  run "$dir/cases" wiki import "$dir/docs/linked" --dry-run
  run "$dir/cases" wiki import "$dir/docs/linked"
  run "$dir/cases" wiki import "$dir/docs/linked"
  run "$dir/cases" wiki show wiki/documents/returns
  snapshot "$dir/.knowledge" > "$dir/before"
  run "$dir/cases" wiki remove wiki/documents/returns
  run "$dir/cases" wiki show wiki/documents/returns
  snapshot "$dir/.knowledge" > "$dir/after"
  changes "$dir/before" "$dir/after" > "$dir/removed"
  jq -n --slurpfile cases "$dir/cases" --slurpfile files "$dir/before" --slurpfile removed "$dir/removed" \
    '{cases: $cases, imported: $files[0], after_remove: $removed[0]}' > "$out/documents.json"
}

# A module without a guide, with an agent at hand.
answer_skill() {
  copy_of "$tag-skill" clean
  : > "$dir/cases"
  CAIRN_LLM_BACKEND=claude AGENT=1 run "$dir/cases" skill generate shop --output "$dir/skill"
  CAIRN_LLM_BACKEND=claude AGENT=1 run "$dir/cases" skill generate shop --top-n 20 --output "$dir/skill-all"
  snapshot "$dir/skill" > "$dir/written"
  jq -n --slurpfile cases "$dir/cases" --slurpfile files "$dir/written" \
    '{cases: $cases, files: $files[0]}' > "$out/skill.json"
}

# One name in a cycle that reaches more than a hundred symbols.
answer_collision() {
  local table
  copy_of "$tag-collision" clean
  : > "$dir/cases"
  run "$dir/cases" impact resolve --guard
  grep -q collision "$dir/stdout" "$dir/stderr" || { echo "--guard saw no collision" >&2; exit 1; }
  : > "$dir/cases"
  for table in with without; do
    [ "$table" = with ] || sqlite3 "$db" 'DROP TABLE dataflow'
    run "$dir/cases" impact resolve
    run "$dir/cases" impact resolve --json
    run "$dir/cases" impact resolve --strict
    run "$dir/cases" impact resolve --strict --json
  done
  save "$dir/cases" "$out/collision.json"
}

answer_tables() {
  enter "$tag-tables"
  cp "$from/baseline.kg" "$dir/index.kg"
  jq -n \
    --argjson columns "$(sqlite3 -json "$dir/index.kg" "SELECT m.name AS tbl, p.name AS col, p.type FROM sqlite_master m, pragma_table_info(m.name) p WHERE m.type = 'table' ORDER BY m.name, p.cid")" \
    --argjson rows "$(sqlite3 "$dir/index.kg" 'SELECT count(*) FROM dataflow')" \
    '{tables: (reduce $columns[] as $c ({}; .[$c.tbl] += [($c.col + " " + $c.type)])), dataflow_rows: $rows}' > "$out/tables.json"
}

answer_reports() {
  local setup
  : > "$root/reports"
  for setup in full clean empty; do
    copy_of "$tag-reports-$setup" "${setup/empty/clean}"
    [ "$setup" != empty ] || { rm -rf .knowledge && mkdir .knowledge; }
    : > "$dir/cases"
    run "$dir/cases" status
    jq -n --arg setup "$setup" --slurpfile cases "$dir/cases" '{setup: $setup, cases: $cases}' >> "$root/reports"
  done
  copy_of "$tag-reports-usage" clean
  : > "$dir/calls"
  start_server
  tool "$dir/calls" find_definition '{"name":"refund_card"}'
  tool "$dir/calls" get_compass '{"module":"shop"}'
  tool "$dir/calls" search '{"query":"refund"}'
  stop_server
  : > "$dir/cases"
  run "$dir/cases" metrics
  run "$dir/cases" metrics --unused
  run "$dir/cases" metrics --json
  run "$dir/cases" knowledge islands
  run "$dir/cases" knowledge islands --json
  run "$dir/cases" knowledge islands --help
  run "$dir/cases" doctor
  run "$dir/cases" doctor --json
  run "$dir/cases" report
  run "$dir/cases" report --json
  jq -n --slurpfile cases "$dir/cases" '{setup: "usage", cases: $cases}' >> "$root/reports"
  save "$root/reports" "$out/reports.json"
}

start_dashboard() {
  local tries=0
  env PATH="$tools_path" "$cairn" dashboard --db "$db" --port 0 > "$dir/dashboard.log" 2>&1 &
  server=$!
  until url="$(grep -o 'http://127\.0\.0\.1:[0-9]*' "$dir/dashboard.log" | head -n 1)" &&
    [ -n "$url" ] && curl -s -o /dev/null "$url/knowledge"; do
    tries=$((tries + 1))
    [ "$tries" -lt 100 ] && kill -0 "$server" || { cat "$dir/dashboard.log" >&2; exit 1; }
    sleep 0.1
  done
}

# The status with the JSON answer, or with the <main> element of a page.
pages() {
  local path status
  for path in "$@"; do
    status="$(curl -s -o "$dir/page.html" -w '%{http_code}' "$url$path")"
    if grep -q '<main' "$dir/page.html"; then
      sed -n '/<main/,/<\/main>/p' "$dir/page.html"
    else
      cat "$dir/page.html"
    fi | sed 's#&\#x2f;#/#g' | mask > "$dir/main.html"
    jq -n --arg path "$path" --argjson status "$status" --rawfile main "$dir/main.html" \
      '{path: $path, status: $status} + (try {json: ($main | fromjson)} catch {main: $main})' >> "$dir/pages"
  done
}

answer_dashboard() {
  : > "$root/dashboard"
  copy_of "$tag-dashboard" clean
  : > "$dir/pages"
  # Usage events, for the history and token answers.
  : > "$dir/calls"
  start_server
  tool "$dir/calls" find_definition '{"name":"refund_card"}'
  tool "$dir/calls" search '{"query":"refund"}'
  stop_server
  start_dashboard
  pages /wiki /documents/returns /documents/cancel-rules \
    '/editor/symbol?name=refund_card' /editor/status '/graph/candidates?name=save' '/graph/neighbors?name=refund_card' \
    /history.json /tokens.json
  stop_server
  save "$dir/pages" "$dir/list"
  jq -n --slurpfile pages "$dir/list" '{setup: "clean", pages: $pages[0]}' >> "$root/dashboard"
  # The editor answer over a leftover guide.
  copy_of "$tag-editor"
  : > "$dir/pages"
  start_dashboard
  pages '/editor/file?path=shop/payments.py' '/editor/file?path=web/order-client.ts'
  stop_server
  save "$dir/pages" "$dir/list"
  jq -n --slurpfile pages "$dir/list" '{setup: "full", pages: $pages[0]}' >> "$root/dashboard"
  save "$root/dashboard" "$out/dashboard.json"
}

capture_case() {
  local name="$1"
  snapshot "$dir/.knowledge" > "$dir/after"
  changes "$dir/before" "$dir/after" > "$dir/written"
  jq -n --arg setup "$name" --slurpfile cases "$dir/cases" --slurpfile files "$dir/written" \
    '{setup: $setup, cases: $cases, files: $files[0]}' >> "$root/capture"
}

capture_setup() {
  copy_of "$tag-capture-$1" clean
  snapshot "$dir/.knowledge" > "$dir/before"
  : > "$dir/cases"
}

answer_capture() {
  local transcript='[{"role":"user","content":"Which card gets the refund?"},{"role":"assistant","content":"The first one."}]'
  : > "$root/capture"
  capture_setup argument
  CAIRN_LLM_BACKEND=claude AGENT=1 run "$dir/cases" memory capture --session-transcript "$transcript" --session-id fixture
  capture_case "drafts, transcript as an argument"
  capture_setup stdin
  printf '%s' "$transcript" > "$dir/transcript"
  CAIRN_LLM_BACKEND=claude AGENT=1 STDIN="$dir/transcript" \
    run "$dir/cases" memory capture --session-transcript-stdin --session-id fixture
  capture_case "drafts, transcript on standard input"
  printf '%s\n' '{"type":"user","message":{"content":"Which card gets the refund?"}}' \
    '{"type":"assistant","message":{"content":[{"type":"text","text":"The first one."}]}}' > "$root/session.jsonl"
  capture_setup hook
  printf '{"transcript_path":"%s","session_id":"fixture"}' "$root/session.jsonl" > "$dir/payload"
  CAIRN_LLM_BACKEND=claude AGENT=1 STDIN="$dir/payload" run "$dir/cases" hooks run session_end
  capture_case "session-end hook, drafts"
  capture_setup hook-empty
  printf '{"session_id":"fixture"}' > "$dir/payload"
  STDIN="$dir/payload" run "$dir/cases" hooks run session_end
  capture_case "session-end hook, no transcript"
  # The files of this run are the queued task, which the changed build no longer writes.
  capture_setup hook-no-agent
  printf '{"transcript_path":"%s","session_id":"fixture"}' "$root/session.jsonl" > "$dir/payload"
  STDIN="$dir/payload" run "$dir/cases" hooks run session_end
  jq -n --arg setup "session-end hook, no agent" --slurpfile cases "$dir/cases" '{setup: $setup, cases: $cases}' >> "$root/capture"
  save "$root/capture" "$out/capture.json"
}

# The key paths of every recorded JSON answer.
answer_keys() {
  local file
  for file in "$out"/*.json; do
    case "$file" in */keys.json | */packages.json | */tables.json | */bundle-files.json) continue ;; esac
    jq --arg file "$(basename "$file")" '
      def keys_of: [paths | map(if type == "number" then "[]" else . end) | join(".")] | unique;
      [.. | objects
       | if has("args") and has("json") then {file: $file, call: (.args | join(" ")), keys: (.json | keys_of)}
         elif has("tool") and has("structured") then {file: $file, call: (.tool + " " + (.arguments | tojson)), keys: (.structured | keys_of)}
         elif has("path") and has("json") then {file: $file, call: .path, keys: (.json | keys_of)}
         else empty end]' "$file"
  done | jq -s 'add' > "$root/keys.json"
  cp "$root/keys.json" "$out/keys.json"
}

# Outside packages of the program and of the extension at the Baseline.
answer_packages() {
  jq -n \
    --argjson cargo "$(git -C "$repo_root" show "$baseline:Cargo.lock" |
      awk -F'"' '/^name = / {name = $2} /^source = / {print name}' |
      LC_ALL=C sort -u | jq -R . | jq -s .)" \
    --argjson npm "$(git -C "$repo_root" show "$baseline:extensions/vscode/package-lock.json" |
      jq '[.packages | keys[] | select(. != "") | sub(".*node_modules/"; "")] | unique')" \
    '{cargo: $cargo, extension: $npm}' > "$out/packages.json"
}

answer_bundle_files() {
  (cd "$from/bundle" && find . -type f | LC_ALL=C sort | while read -r file; do
    jq -n --arg path "${file#./}" --arg sha256 "$(shasum -a 256 "$file" | cut -d' ' -f1)" '{path: $path, sha256: $sha256}'
  done) | jq -s . > "$out/bundle-files.json"
}

# Answers over the recorded store and bundle of the first folder, written under the second.
replay() {
  from="$1"
  out="$2/answers"
  tag="$3"
  mkdir -p "$out"
  answer_unknown
  answer_graph
  answer_stories
  answer_search
  answer_context
  answer_checks
  answer_leftovers
  answer_uninstall
  answer_mcp
  answer_generate_flow
  answer_knowledge
  answer_memory
  answer_documents
  answer_skill
  answer_collision
  answer_tables
  answer_reports
  answer_dashboard
  answer_capture
  answer_keys
  answer_packages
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
    [ "$name" = bundle-files.json ] || diff -u "$here/answers/$name" "$1/answers/$name" >&2 || failed=1
  done
  return "$failed"
}

if [ "$mode" = --record ]; then
  build "$here" recorded
  rm -rf "$here/answers"
  replay "$here" "$here" recorded
  answer_bundle_files
else
  build "$root/fresh" fresh
  bundle_of "$here" kept > "$root/bundle.kept"
  bundle_of "$root/fresh" made > "$root/bundle.made"
  diff -u "$root/bundle.kept" "$root/bundle.made" >&2
  replay "$root/fresh" "$root/fresh" fresh
  replay "$here" "$root/kept" kept
  from="$here"
  answer_bundle_files
  diff -u "$here/answers/bundle-files.json" "$out/bundle-files.json" >&2
  same_answers "$root/fresh"
  same_answers "$root/kept"
  echo "no difference"
fi
