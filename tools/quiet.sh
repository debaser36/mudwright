#!/usr/bin/env bash
# Run a command and print nothing if it succeeds. If it fails, print the first QUIET_LINES
# lines of its combined output (default 60) and how many more there were.
set -uo pipefail
out=$("$@" 2>&1)
rc=$?
if ((rc != 0)); then
  limit=${QUIET_LINES:-60}
  total=$(printf '%s\n' "$out" | wc -l)
  printf '%s\n' "$out" | head -n "$limit"
  if ((total > limit)); then
    echo "… $((total - limit)) more lines; rerun with QUIET_LINES=$total to see them"
  fi
fi
exit "$rc"
