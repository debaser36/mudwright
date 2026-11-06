#!/usr/bin/env bash
# Run up to N work units of /implement, each in a fresh headless Claude session.
# Usage: auto.sh [N] [budget in USD per run] [permission mode]
# Stops early when impl/STOP exists, the working tree isn't clean, a run fails,
# a run leaves uncommitted changes, or a run makes no commit (nothing left, or stuck).
# Each run's JSON result, with its cost, goes to impl/runs/ (not committed).
set -uo pipefail
n=${1:-1}
budget=${2:-10}
mode=${3:-auto}
cd "$(dirname "$0")/.." || exit 1
mkdir -p impl/runs

for ((i = 1; i <= n; i++)); do
  if [[ -e impl/STOP ]]; then
    echo "auto: impl/STOP exists; stopping"
    break
  fi
  if [[ -n $(git status --porcelain) ]]; then
    echo "auto: working tree not clean; stopping"
    break
  fi
  before=$(git rev-parse HEAD)
  log="impl/runs/$(date +%Y%m%d-%H%M%S).json"
  claude -p "/implement next" \
    --permission-mode "$mode" \
    --permission-prompts none \
    --max-budget-usd "$budget" \
    --output-format json >"$log"
  rc=$?
  summary=$(python3 - "$log" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as e:
    print(f"unreadable result ({e})")
    sys.exit()
lines = (d.get("result") or "").strip().splitlines()
print(f"${d.get('total_cost_usd', 0):.2f}  {lines[-1] if lines else '(no result)'}")
PY
  )
  after=$(git rev-parse HEAD)
  commit="no commit"
  [[ $after != "$before" ]] && commit=$(git log -1 --format=%s)
  echo "auto: run $i/$n: $summary ($commit)"
  if ((rc != 0)); then
    echo "auto: claude exited with code $rc; stopping (log: $log)"
    break
  fi
  if [[ -n $(git status --porcelain) ]]; then
    echo "auto: the run left uncommitted changes; stopping (log: $log)"
    break
  fi
  if [[ $after == "$before" ]]; then
    echo "auto: the run made no commit; stopping (log: $log)"
    break
  fi
done
