#!/usr/bin/env bash
# PostToolUse hook: after Claude edits a Markdown file in this repo, regenerate the
# doc index and run lint, spellcheck and doc checks. Silent on success; on failure
# the errors go to stderr and exit code 2 feeds them back to Claude.
set -uo pipefail

cd "${CLAUDE_PROJECT_DIR:-$(dirname "$0")/../..}" || exit 0

input=${HOOK_INPUT:-$(cat)}
# Pull file_path out of the hook's JSON without needing the dev shell's tools.
file=$(sed -n 's/.*"file_path" *: *"\([^"]*\)".*/\1/p' <<<"$input" | head -n 1)
[[ $file == *.md && $file == "$PWD"/* ]] || exit 0

# Outside the dev shell (no direnv), re-run this script inside it.
for tool in rumdl typos python3; do
  if ! command -v "$tool" >/dev/null 2>&1; then
    [[ -n ${HOOK_INPUT:-} ]] && exit 0 # already inside and still missing: give up quietly
    HOOK_INPUT=$input exec nix develop --quiet --option warn-dirty false --command "$0"
  fi
done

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
