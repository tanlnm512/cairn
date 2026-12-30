#!/usr/bin/env bash
# Usage: measure.sh CHANGED_BINARY BASELINE_BINARY [SCRATCH_DIR]
# Both must be release builds. Fails when a command is slower than the Baseline by more
# than 10% or 20 ms, whichever is larger.
set -euo pipefail

usage() { echo "usage: measure.sh CHANGED_BINARY BASELINE_BINARY [SCRATCH_DIR]" >&2; exit 2; }
[ $# -ge 2 ] && [ $# -le 3 ] || usage
absolute() { echo "$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"; }
here="$(cd "$(dirname "$0")" && pwd -P)"
repo_root="$(git -C "$here" rev-parse --show-toplevel)"
baseline=74209c94
changed="$(absolute "$1")"
base="$(absolute "$2")"
scratch="${3:-${TMPDIR:-/tmp}}"
mkdir -p "$scratch"
root="$(mktemp -d "$(cd "$scratch" && pwd -P)/measure.XXXXXX")"
trap 'rm -rf "$root"' EXIT

mkdir "$root/source"
git -C "$repo_root" archive "$baseline" | tar -x -C "$root/source"

for name in $(compgen -e); do
  case "$name" in CAIRN_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash COLUMNS=300 LC_ALL=en_US.UTF-8 TZ=UTC NO_PROXY=127.0.0.1

# Each side has its own copy of the workspace, home, store and knowledge folder.
side() {
  side="$1"
  if [ "$side" = base ]; then cairn="$base"; else cairn="$changed"; fi
  export HOME="$root/$side/home" CAIRN_HOME="$root/$side/home" CAIRN_KNOWLEDGE="$root/$side/knowledge"
  cd "$root/$side/cairn"
}

# Registers the side's workspace and sets db to its store, where `context` looks too.
register() {
  "$cairn" init --no-build --workspace "$PWD" > /dev/null
  db="$CAIRN_HOME/$(jq -r --arg ws "$PWD" '.[$ws]' "$CAIRN_HOME/workspaces.json")/.kg"
}

# Odd entries are imported documents, even ones memories.
entries="$root/entries"
mkdir -p "$entries/wiki/documents" "$entries/memory/tribal"
awk -v folder="$entries" 'BEGIN {
  for (i = 1; i <= 800; i++) {
    file = folder (i % 2 ? "/wiki/documents/" : "/memory/tribal/") "entry-" i ".md"
    printf "---\ntype: %s\ntitle: Entry %d\nokf_version: \"0.2\"\n", (i % 2 ? "Document" : "Tribal-decision"), i > file
    if (i % 2 == 0) printf "resource: rust/crates/cairn-cli/src/lib.rs\nmemory_status: tribal\nmemory_tier: tribal\nmemory_type: decision\nmemory_score: 0.7\n" > file
    printf "---\n\nEntry %d uses \140resolve_store\140 in \140rust/crates/cairn-cli/src/lib.rs\140.\n", i > file
    close(file)
  }
}'

# Both sides start from the same Baseline store.
mkdir -p "$root/seed/home" "$root/seed/cairn/.git"
cp -R "$root/source/." "$root/seed/cairn"
side seed
cairn="$base"
export CAIRN_KNOWLEDGE="$entries"
register
"$cairn" index --workspace "$PWD" > /dev/null
"$cairn" checkpoint --db "$db" > /dev/null
seed_db="$db"
for name in base new; do
  mkdir -p "$root/$name/home"
  cp -R "$root/seed/cairn" "$root/$name/cairn"
  cp -R "$entries" "$root/$name/knowledge"
  side "$name"
  register
  cp "$seed_db" "$db"
  "$cairn" sync --workspace "$PWD" > /dev/null
  echo "$db" > "$root/$name.db"
done

# Wall time in seconds of one run.
timed() {
  perl -MTime::HiRes=time -e '
    open(my $out, ">&", \*STDOUT) or die; open(STDOUT, ">", "/dev/null"); open(STDERR, ">", "/dev/null");
    my $start = time;
    system(@ARGV) == 0 or do { print $out "failed: @ARGV\n"; exit 1 };
    printf $out "%.6f\n", time - $start;' "$@"
}

median() { sort -n "$1" | sed -n 3p; }

nothing() { :; }
change_a_file() { echo "// measured $1" >> rust/crates/cairn-cli/src/lib.rs; }

failed=0
# row LABEL PREPARE COMMAND...; one warm-up, then five runs, the sides in turns.
# DB stands for the side's store and WS for its workspace.
row() {
  local label="$1" prepare="$2" round name taken arg
  shift 2
  : > "$root/base.times"
  : > "$root/new.times"
  for round in 0 1 2 3 4 5; do
    for name in base new; do
      side "$name"
      db="$(cat "$root/$name.db")"
      "$prepare" "$round"
      local command=("$cairn")
      for arg in "$@"; do
        case "$arg" in
          DB) command+=("$db") ;;
          WS) command+=("$PWD") ;;
          *) command+=("$arg") ;;
        esac
      done
      taken="$(timed "${command[@]}")" || { echo "$label: $name $taken" >&2; exit 1; }
      [ "$round" = 0 ] || echo "$taken" >> "$root/$name.times"
    done
  done
  awk -v row="$label" -v base="$(median "$root/base.times")" -v new="$(median "$root/new.times")" 'BEGIN {
    limit = base * 0.10 > 0.020 ? base * 0.10 : 0.020
    printf "%-10s baseline %.3f s  new %.3f s  added %+.3f s  limit %.3f s  %s\n",
      row, base, new, new - base, limit, (new - base <= limit ? "ok" : "OVER")
    exit (new - base <= limit ? 0 : 1) }' || failed=1
}

row status nothing status --db DB
row index nothing index --workspace WS --db DB
row sync change_a_file sync --workspace WS --db DB
row search nothing search "resolve the store path" --db DB
row impact nothing impact resolve_store --db DB
row callers nothing callers resolve_store --db DB
row context nothing context rust/crates/cairn-cli/src/lib.rs

echo "binary bytes: baseline $(wc -c < "$base" | tr -d ' ')  new $(wc -c < "$changed" | tr -d ' ')"
rust_lines() { find "$1/rust/crates" -name '*.rs' -exec cat {} + | wc -l | tr -d ' '; }
echo "Rust lines: baseline $(rust_lines "$root/source")  new $(rust_lines "$repo_root")"
exit "$failed"
