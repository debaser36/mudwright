#!/usr/bin/env bash
# PreToolUse hook on Bash: before Claude runs `git commit`, run `just gate`. A failing gate
# blocks the commit (exit 2) and feeds the shortened failure back to Claude.
set -uo pipefail

input=${HOOK_INPUT:-$(cat)}
# The command string from the hook's JSON, with JSON escapes (\n, \") left in place.
cmd=$(sed -n 's/.*"command" *: *"\(\([^"\\]\|\\.\)*\)".*/\1/p' <<<"$input" | head -n 1)
# `git [-C dir | -c key=value]... commit` at the start of the command or after ; & | ( \n $(
runs_commit='(^|[;&|(]|\\n|\$\()[[:space:]]*(env[[:space:]]+([^[:space:]]+=[^[:space:]]*[[:space:]]+)*)?git([[:space:]]+-[Cc][[:space:]]+[^[:space:]]+)*[[:space:]]+commit([[:space:]]|$)'
[[ $cmd =~ $runs_commit ]] || exit 0

cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 0

if ! command -v just >/dev/null 2>&1; then
  if [[ -n ${HOOK_INPUT:-} ]]; then
    echo "Commit blocked: the dev shell's tools are missing, so \`just gate\` can't run." >&2
    exit 2
  fi
  HOOK_INPUT=$input exec nix develop --quiet --option warn-dirty false --command "$0"
fi

if ! out=$(just gate 2>&1); then
  printf 'Commit blocked: `just gate` failed. Fix this, then commit again.\n%s\n' "$out" >&2
  exit 2
fi
exit 0
