#!/usr/bin/env bash
# PostToolUse hook: rustfmt each Rust file Claude edits, so formatting never costs a turn.
# Always silent: a file that doesn't parse yet is left for cargo to report.
set -uo pipefail

cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 0

input=${HOOK_INPUT:-$(cat)}
file=$(sed -n 's/.*"file_path" *: *"\([^"]*\)".*/\1/p' <<<"$input" | head -n 1)
[[ $file == *.rs && $file == "$PWD"/* && -f $file ]] || exit 0

if ! command -v rustfmt >/dev/null 2>&1; then
  [[ -n ${HOOK_INPUT:-} ]] && exit 0
  HOOK_INPUT=$input exec nix develop --quiet --option warn-dirty false --command "$0"
fi

rustfmt --quiet "$file" >/dev/null 2>&1
exit 0
