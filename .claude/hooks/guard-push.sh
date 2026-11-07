#!/usr/bin/env bash
# PreToolUse hook on Bash: Claude may push only `main` or a milestone tag to origin, each as
# its own command (`git push origin main`, `git push origin m<N>`), as /milestone-close does.
# Any other command that runs `git push` is blocked. Text that merely mentions it, such as a
# heredoc or a grep pattern, isn't in command position and passes.
set -uo pipefail

input=$(cat)
# The command string from the hook's JSON, with JSON escapes (\n, \") left in place.
cmd=$(sed -n 's/.*"command" *: *"\(\([^"\\]\|\\.\)*\)".*/\1/p' <<<"$input" | head -n 1)

# `git [-C dir | -c key=value]... push` at the start of the command or after ; & | ( \n $(
runs_push='(^|[;&|(]|\\n|\$\()[[:space:]]*(env[[:space:]]+([^[:space:]]+=[^[:space:]]*[[:space:]]+)*)?git([[:space:]]+-[Cc][[:space:]]+[^[:space:]]+)*[[:space:]]+push([[:space:]]|$)'
[[ $cmd =~ $runs_push ]] || exit 0
[[ $cmd =~ ^git\ push\ origin\ (main|m[0-9]+)$ ]] && exit 0

echo "Push blocked: Claude may only run \`git push origin main\` or \`git push origin m<N>\`, each as its own command." >&2
exit 2
