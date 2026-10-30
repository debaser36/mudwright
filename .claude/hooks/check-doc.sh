#!/usr/bin/env bash
# PostToolUse hook: after Claude edits a Markdown file in this repo, regenerate the
# doc index and run lint, spellcheck and doc checks. Silent on success; on failure
# the errors go to stderr and exit code 2 feeds them back to Claude.
set -uo pipefail

cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 0

# Outside the dev shell (no direnv), re-run this script inside it. stdin is inherited.
if [[ -z ${CHECK_DOC_IN_SHELL:-} ]]; then
  for tool in rumdl typos python3; do
    command -v "$tool" >/dev/null 2>&1 || CHECK_DOC_IN_SHELL=1 exec nix develop --quiet --option warn-dirty false --command "$0"
  done
fi

file=$(python3 -c 'import json, sys; print(json.load(sys.stdin).get("tool_input", {}).get("file_path", ""))') || exit 0
[[ $file == *.md && $file == "$PWD"/* ]] || exit 0

fail=0
run() {
  local out
  if ! out=$("$@" 2>&1); then
    printf '%s\n' "$out" >&2
    fail=1
  fi
}

run python3 tools/check_docs.py index
run rumdl check --quiet "$file"
run typos "$file"
run python3 tools/check_docs.py check

exit $((fail * 2))
