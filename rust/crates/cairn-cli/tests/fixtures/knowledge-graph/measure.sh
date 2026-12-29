#!/usr/bin/env bash
# Usage: measure.sh CAIRN_BINARY [BASELINE_BINARY [SCRATCH_DIR]]
# Both must be release builds. Without a Baseline binary it is built from git.
set -euo pipefail

usage() { echo "usage: measure.sh CAIRN_BINARY [BASELINE_BINARY [SCRATCH_DIR]]" >&2; exit 2; }
[ $# -ge 1 ] && [ $# -le 3 ] || usage
absolute() { echo "$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"; }
here="$(cd "$(dirname "$0")" && pwd -P)"
repo_root="$(git -C "$here" rev-parse --show-toplevel)"
baseline=cf57e71f
under_test="$(absolute "$1")"
given="${2:-}"
[ -z "$given" ] || given="$(absolute "$given")"
scratch="${3:-${TMPDIR:-/tmp}}"
mkdir -p "$scratch"
root="$(mktemp -d "$(cd "$scratch" && pwd -P)/measure.XXXXXX")"
servers=
stop_servers() {
  local pid
  for pid in $servers; do
    kill "$pid" 2>/dev/null || true
    wait "$pid" 2>/dev/null || true
  done
  servers=
}
cleanup() {
  stop_servers
  rm -rf "$root"
}
trap cleanup EXIT

bin_new="$root/cairn-new"
cp "$under_test" "$bin_new"
mkdir "$root/source"
git -C "$repo_root" archive "$baseline" | tar -x -C "$root/source"
if [ -n "$given" ]; then
  bin_base="$given"
else
  # A profile of its own, because "release" would replace the binary of this tree.
  CARGO_TARGET_DIR="$repo_root/rust/target" cargo build \
    --config "profile.fixture-baseline.inherits='release'" --profile fixture-baseline \
    --manifest-path "$root/source/Cargo.toml" -p cairn-cli >&2
  bin_base="$root/cairn-baseline"
  cp "$repo_root/rust/target/fixture-baseline/cairn" "$bin_base"
  rm -rf "$repo_root/rust/target/fixture-baseline"
fi

for name in $(compgen -e); do
  case "$name" in CAIRN_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash COLUMNS=300 LC_ALL=en_US.UTF-8 TZ=UTC NO_PROXY=127.0.0.1

# Each side has its own copy of the workspace, home, store and knowledge folder.
side() {
  side="$1"
  if [ "$side" = base ]; then cairn="$bin_base"; else cairn="$bin_new"; fi
  export HOME="$root/$side/home" CAIRN_HOME="$root/$side/home" CAIRN_KNOWLEDGE="$root/$side/knowledge"
  db="$root/$side/index.kg"
  cd "$root/$side/cairn"
}

for name in base new; do
  mkdir -p "$root/$name/home" "$root/$name/knowledge" "$root/$name/cairn/.git"
  cp -R "$root/source/." "$root/$name/cairn"
  side "$name"
  "$cairn" index --workspace "$PWD" --db "$db" > /dev/null
done

side base
names() {
  sqlite3 "$db" "SELECT s.name FROM symbols s JOIN files f ON f.id = s.file_id
    WHERE s.name GLOB '*[A-Z_]*' AND s.name NOT GLOB '*[^A-Za-z0-9_]*'
    GROUP BY s.name HAVING count(DISTINCT f.path || ':' || s.line_start) $1 ORDER BY s.name"
}
names '= 1' > "$root/unique"
names '> 1' > "$root/ambiguous"
sqlite3 "$db" "SELECT path FROM files ORDER BY path" > "$root/paths"

symbol=
while read -r candidate; do
  if "$cairn" impact "$candidate" --db "$db" > /dev/null 2>&1; then
    symbol="$candidate"
    break
  fi
done < "$root/unique"
[ -n "$symbol" ] || { echo "no symbol with callers" >&2; exit 1; }

# entries FIRST LAST FOLDER: odd numbers are imported documents, even ones memories.
# Each names 24 things (16 unique names, 4 ambiguous ones, 2 paths, 2 missing names);
# the first seven also name the measured symbol.
entries() {
  awk -v first="$1" -v last="$2" -v folder="$3" -v symbol="$symbol" -v seed=1729 '
    FNR == 1 { list++ }
    list == 1 { unique[u++] = $0; next }
    list == 2 { many[m++] = $0; next }
    { path[p++] = $0 }
    function id(i) { return sprintf(i % 2 ? "wiki/documents/entry-%04d" : "memory/tribal/entry-%04d", i) }
    END {
      for (i = first; i <= last; i++) {
        file = folder "/" id(i) ".md"
        printf "---\ntype: %s\ntitle: Entry %04d\ngenerated:\n  by: cairn/0.28.0\n  at: \"2026-03-%02dT09:00:00Z\"\nokf_version: \"0.2\"\n", (i % 2 ? "Document" : "Tribal-decision"), i, 1 + i % 28 > file
        if (i % 2 == 0) printf "memory_status: tribal\nmemory_tier: tribal\nmemory_type: decision\nmemory_score: 0.7\n" > file
        printf "---\n\nEntry %04d follows %s.\n", i, id(i > 1 ? i - 1 : last) > file
        for (j = 0; j < 16; j++) {
          name = unique[(seed + i * 16 + j) % u]
          if (j == 0 && i <= 7) name = symbol
          printf "It uses `%s`.\n", name > file
        }
        for (j = 0; j < 4; j++) printf "It may mean `%s`.\n", many[(seed + i * 4 + j) % m] > file
        for (j = 0; j < 2; j++) printf "See `%s`.\n", path[(seed + i * 2 + j) % p] > file
        for (j = 0; j < 2; j++) printf "Never built: `missing_%04d_%d`.\n", i, j > file
        close(file)
      }
    }' "$root/unique" "$root/ambiguous" "$root/paths"
}
mkdir -p "$root/entries/wiki/documents" "$root/entries/memory/tribal"
entries 1 800 "$root/entries"
for name in base new; do cp -R "$root/entries/." "$root/$name/knowledge"; done

# The mean wall time in seconds of REPS runs; {n} in an argument becomes the run number.
mean_of() {
  perl -MTime::HiRes=time -e '
    my $reps = shift; my $stamp = shift; my @command = @ARGV;
    open(my $out, ">&", \*STDOUT) or die; open(STDOUT, ">", "/dev/null"); open(STDERR, ">", "/dev/null");
    my $start = time;
    for my $n (1 .. $reps) {
      my @args = @command; s/\{n\}/$stamp-$n/g for @args;
      system(@args) == 0 or do { print $out "failed: @args\n"; exit 1 };
    }
    printf $out "%.6f\n", (time - $start) / $reps;' "$@"
}

nothing() { :; }

median() { sort -n "$1" | sed -n 3p; }
spread() { sort -n "$1" | sed -n '1p;$p' | paste -sd' ' - | awk '{printf "%.3f", $2 - $1}'; }

report() {
  awk -v row="$1" -v base="$2" -v new="$3" -v limit="$4" -v sb="$5" -v sn="$6" 'BEGIN {
    printf "%-28s baseline %.3f s (spread %s)  new %.3f s (spread %s)  added %+.3f s  limit %s s  %s\n",
      row, base, sb, new, sn, new - base, limit, (new - base <= limit ? "ok" : "OVER") }'
}

# row LABEL LIMIT REPS PREPARE COMMAND...; one warm-up, then five runs, the sides in turns.
# DB stands for the side's store and WS for its workspace.
row() {
  local label="$1" limit="$2" reps="$3" prepare="$4" round name taken arg
  shift 4
  : > "$root/base.times"
  : > "$root/new.times"
  for round in 0 1 2 3 4 5; do
    for name in base new; do
      side "$name"
      "$prepare" "$round"
      local command=("$cairn")
      for arg in "$@"; do
        case "$arg" in
          DB) command+=("$db") ;;
          WS) command+=("$PWD") ;;
          *) command+=("$arg") ;;
        esac
      done
      taken="$(mean_of "$reps" "$round" "${command[@]}")" || { echo "$label: $name $taken" >&2; exit 1; }
      [ "$round" = 0 ] || echo "$taken" >> "$root/$name.times"
    done
  done
  report "$label" "$(median "$root/base.times")" "$(median "$root/new.times")" "$limit" \
    "$(spread "$root/base.times")" "$(spread "$root/new.times")"
}

change_a_file() { echo "// measured $1" >> rust/crates/cairn-cli/src/lib.rs; }

# The first sync of a store that only the Baseline has written.
pristine() {
  rm -rf "$root/$side/first"
  mkdir "$root/$side/first"
  cp "$root/pristine.kg" "$root/$side/first/index.kg"
  cp -R "$root/entries" "$root/$side/first/knowledge"
  db="$root/$side/first/index.kg"
  export CAIRN_KNOWLEDGE="$root/$side/first/knowledge"
}

echo "workspace: $(sqlite3 "$root/base/index.kg" 'SELECT count(*) FROM files') files, $(sqlite3 "$root/base/index.kg" 'SELECT count(*) FROM symbols') symbols"
echo "knowledge: 800 entries with 24 names each; measured symbol: $symbol"

# Both sides start from the same Baseline store, so that the first build is a real one.
side base
"$cairn" checkpoint --db "$db" > /dev/null
cp "$db" "$root/pristine.kg"
: > "$root/base.times"
: > "$root/new.times"
for round in 0 1 2 3 4 5; do
  for name in base new; do
    side "$name"
    pristine
    taken="$(mean_of 1 "$round" "$cairn" sync --workspace "$root/base/cairn" --db "$db")" ||
      { echo "first build: $name $taken" >&2; exit 1; }
    [ "$round" = 0 ] || echo "$taken" >> "$root/$name.times"
  done
done
report "first sync of an older store" "$(median "$root/base.times")" "$(median "$root/new.times")" 1.0 \
  "$(spread "$root/base.times")" "$(spread "$root/new.times")"

for name in base new; do
  side "$name"
  "$cairn" sync --workspace "$PWD" --db "$db" > /dev/null
done

row "index" 0.3 1 nothing index --workspace WS --db DB
row "sync, nothing changed" 0.1 20 nothing sync --workspace WS --db DB
row "sync, one code file changed" 0.15 1 change_a_file sync --workspace WS --db DB
row "impact" 0.02 20 nothing impact "$symbol" --db DB

session_of() {
  curl -sS -D "$root/$1/headers" -o /dev/null -H 'Content-Type: application/json' \
    -H 'Accept: application/json, text/event-stream' \
    -d '{"jsonrpc":"2.0","id":1,"method":"initialize","params":{"protocolVersion":"2025-03-26","capabilities":{},"clientInfo":{"name":"measure","version":"0"}}}' \
    "http://127.0.0.1:$2/mcp"
  tr -d '\r' < "$root/$1/headers" | sed -n 's/^mcp-session-id: //p'
}

mcp_post() {
  curl -sS -H 'Content-Type: application/json' -H 'Accept: application/json, text/event-stream' \
    -H "mcp-session-id: $2" -w '%{stderr}%{time_total}\n' -d "$3" "http://127.0.0.1:$1/mcp"
}

explore_row() {
  local name port session tries round i base_port=0 base_session= new_port=0 new_session=
  for name in base new; do
    side "$name"
    port=$((20000 + RANDOM % 20000))
    "$cairn" serve run --db "$db" --port "$port" > "$root/$name/serve.log" 2>&1 &
    servers="$servers $!"
    tries=0
    until curl -s -o /dev/null "http://127.0.0.1:$port/healthz"; do
      tries=$((tries + 1))
      [ "$tries" -lt 100 ] || { cat "$root/$name/serve.log" >&2; exit 1; }
      sleep 0.1
    done
    session="$(session_of "$name" "$port")"
    mcp_post "$port" "$session" '{"jsonrpc":"2.0","method":"notifications/initialized"}' > /dev/null 2>&1
    if [ "$name" = base ]; then base_port=$port base_session=$session; else new_port=$port new_session=$session; fi
    : > "$root/$name.times"
  done
  for round in 0 1 2 3 4 5; do
    for name in base new; do
      if [ "$name" = base ]; then port=$base_port session=$base_session; else port=$new_port session=$new_session; fi
      : > "$root/calls"
      for i in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20; do
        mcp_post "$port" "$session" "{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":{\"name\":\"explore\",\"arguments\":{\"query\":\"$symbol\"}}}" \
          2>> "$root/calls" > "$root/answer"
        grep -q "=== explore" "$root/answer" || { echo "explore: $name failed" >&2; cat "$root/answer" >&2; exit 1; }
      done
      [ "$round" = 0 ] || awk '{s += $1} END {printf "%.6f\n", s / NR}' "$root/calls" >> "$root/$name.times"
    done
  done
  stop_servers
  report "explore" "$(median "$root/base.times")" "$(median "$root/new.times")" 0.02 \
    "$(spread "$root/base.times")" "$(spread "$root/new.times")"
}
explore_row

row "memory record" 0.1 20 nothing memory record decision "Measured note {n}" \
  --body "Note {n} is about $symbol." --db DB

side new
if "$cairn" knowledge suggest --help > /dev/null 2>&1; then
  entries 801 1000 "$CAIRN_KNOWLEDGE"
  "$cairn" memory embed --db "$db" > /dev/null
  "$cairn" sync --workspace "$PWD" --db "$db" > /dev/null
  : > "$root/new.times"
  for round in 0 1 2 3 4 5; do
    taken="$(mean_of 1 "$round" "$cairn" knowledge suggest --db "$db")" || { echo "suggest: $taken" >&2; exit 1; }
    [ "$round" = 0 ] || echo "$taken" >> "$root/new.times"
  done
  echo "suggest, 1,000 entries      new $(median "$root/new.times") s (spread $(spread "$root/new.times"))  limit 2.0 s"
else
  echo "suggest, 1,000 entries      not measured: this binary has no knowledge suggest"
fi
