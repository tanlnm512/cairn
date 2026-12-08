#!/usr/bin/env bash
set -euo pipefail
subject="$(head -n1 "$1")"
pattern='^((feat|fix|chore|docs|ci|refactor|perf|test|build|style|revert)(\([a-z0-9._/-]+\))?!?: .+|Merge .+|Revert ".+)$'
[[ "$subject" =~ $pattern ]] || { echo "commit subject must be 'type(scope): subject'; got: $subject" >&2; exit 1; }
