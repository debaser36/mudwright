#!/usr/bin/env bash
# Wait for the GitHub Actions CI run of a commit (default HEAD) and report its result.
# Success prints one line; failure prints the tail of the failed steps' logs.
# Exit codes: 0 success, 1 failed, 2 no result within CI_WAIT_MINUTES (default 90).
# Needs the gh CLI, logged in with read access to the repository's Actions.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 2

if ! gh auth status >/dev/null 2>&1; then
  echo "ci-wait: gh isn't logged in; see README, Where things run"
  exit 2
fi
sha=$(git rev-parse "${1:-HEAD}") || exit 2
short=${sha:0:7}
deadline=$((SECONDS + ${CI_WAIT_MINUTES:-90} * 60))

id=""
until [[ -n $id ]]; do
  id=$(gh run list --workflow ci.yml --commit "$sha" --json databaseId --jq '.[0].databaseId // empty' 2>/dev/null)
  [[ -n $id ]] && break
  if ((SECONDS > deadline)); then
    echo "ci-wait: no CI run started for $short"
    exit 2
  fi
  sleep 20
done

while :; do
  state=$(gh run view "$id" --json status,conclusion --jq '.status + " " + .conclusion' 2>/dev/null)
  [[ $state == completed* ]] && break
  if ((SECONDS > deadline)); then
    echo "ci-wait: run $id for $short is still ${state%% *}"
    exit 2
  fi
  sleep 30
done

conclusion=${state#completed }
if [[ $conclusion == success ]]; then
  echo "ci: success (run $id, $short)"
  exit 0
fi
echo "ci: $conclusion (run $id, $short). Failed steps, last ${CI_LOG_LINES:-80} lines:"
gh run view "$id" --log-failed 2>&1 | tail -n "${CI_LOG_LINES:-80}"
exit 1
