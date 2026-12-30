#!/usr/bin/env bash
# Usage: compat.sh CHANGED_BINARY BASELINE_BINARY [SCRATCH_DIR]
# The Baseline reads a store and knowledge folder that the changed build wrote.
set -euo pipefail

usage() { echo "usage: compat.sh CHANGED_BINARY BASELINE_BINARY [SCRATCH_DIR]" >&2; exit 2; }
[ $# -ge 2 ] && [ $# -le 3 ] || usage
absolute() { echo "$(cd "$(dirname "$1")" && pwd -P)/$(basename "$1")"; }
here="$(cd "$(dirname "$0")" && pwd -P)"
changed="$(absolute "$1")"
base="$(absolute "$2")"
scratch="${3:-${TMPDIR:-/tmp}}"
mkdir -p "$scratch"
root="$(mktemp -d "$(cd "$scratch" && pwd -P)/compat.XXXXXX")"
trap 'rm -rf "$root"' EXIT

for name in $(compgen -e); do
  case "$name" in CAIRN_*) unset "$name" ;; esac
done
export CAIRN_EMBED_BACKEND=hash LC_ALL=en_US.UTF-8 TZ=UTC NO_PROXY=127.0.0.1
export HOME="$root/home" CAIRN_HOME="$root/home" CAIRN_KNOWLEDGE="$root/.knowledge"
mkdir -p "$HOME" "$root/repo/.git" "$CAIRN_KNOWLEDGE"
cp -R "$here/project/." "$root/repo"
db="$root/index.kg"
cd "$root"

"$changed" index --workspace "$root" --db "$db" > /dev/null
"$changed" knowledge add --title "Parcel note" --body "A parcel waits a week." > /dev/null
"$changed" memory record decision "Compat note" --body "Card refunds are paid by refund_card." \
  --resource shop/payments.py --confidence 0.95 --db "$db" > /dev/null
id="$(cd "$CAIRN_KNOWLEDGE" && ls memory/*/compat-note-*.md | head -n 1 | sed 's/\.md$//')"
"$changed" memory promote "$id" --db "$db" > /dev/null

failed=0
old() {
  local code=0
  "$base" "$@" > "$root/out" 2>&1 || code=$?
  echo "baseline $1: exit $code"
  [ "$code" = 0 ] || { cat "$root/out" >&2; failed=1; }
}
old status --db "$db"
old impact refund_card --db "$db"
old search refund --db "$db"
old sync --workspace "$root" --db "$db"
old index --workspace "$root" --db "$db"
exit "$failed"
