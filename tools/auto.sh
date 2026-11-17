#!/usr/bin/env bash
# Run up to N work units of /implement, each in a fresh headless Claude session.
# Usage: auto.sh [N] [budget in USD per run] [permission mode] [jobs]
#
# jobs 1 (default): the units run one after another in this checkout, on main.
# jobs J > 1: up to J units run at once, each in a slot: a git worktree in ../<repo>-slots/<k>
# (MUDWRIGHT_SLOTS overrides the directory) on branch slot/<k>, kept between batches with its own
# target dir. A unit claims its requirements (`just claim`), so units in other slots pick others,
# and puts its commits on main itself (`just land`). A milestone close waits until no unit runs,
# then runs alone in this checkout.
#
# Stops early when impl/STOP exists, the working tree isn't clean, a run fails, a run leaves
# uncommitted changes (in a slot: or commits that aren't on main), or a run makes no commit
# (nothing left, or stuck). With jobs > 1, stopping starts no new unit and lets running ones finish.
# Each run's JSON result, with its cost, goes to impl/runs/ (not committed).
set -uo pipefail
n=${1:-1}
budget=${2:-10}
mode=${3:-auto}
jobs=${4:-1}
cd "$(dirname "$0")/.." || exit 1
root=$PWD
mkdir -p impl/runs

# claude_unit <dir> <log> [slot]: one `/implement next` session in <dir>; returns its exit code.
claude_unit() {
  (cd "$1" && env ${3:+MUDWRIGHT_SLOT=$3} claude -p "/implement next" \
    --permission-mode "$mode" \
    --permission-prompts none \
    --max-budget-usd "$budget" \
    --output-format json) >"$2"
}

# summary <log>: the run's cost and the last line of its result.
summary() {
  python3 - "$1" <<'PY'
import json, sys
try:
    d = json.load(open(sys.argv[1], encoding="utf-8"))
except Exception as e:
    print(f"unreadable result ({e})")
    sys.exit()
lines = (d.get("result") or "").strip().splitlines()
print(f"${d.get('total_cost_usd', 0):.2f}  {lines[-1] if lines else '(no result)'}")
PY
}

# unit_here <label>: one unit in this checkout, on main; returns 1 when the batch must stop.
unit_here() {
  local before after log rc commit
  if [[ -e impl/STOP ]]; then
    echo "auto: impl/STOP exists; stopping"
    return 1
  fi
  if [[ -n $(git status --porcelain) ]]; then
    echo "auto: working tree not clean; stopping"
    return 1
  fi
  before=$(git rev-parse HEAD)
  log="impl/runs/$(date +%Y%m%d-%H%M%S).json"
  claude_unit "$root" "$log"
  rc=$?
  after=$(git rev-parse HEAD)
  commit="no commit"
  [[ $after != "$before" ]] && commit=$(git log -1 --format=%s)
  echo "auto: run $1: $(summary "$log") ($commit)"
  if ((rc != 0)); then
    echo "auto: claude exited with code $rc; stopping (log: $log)"
    return 1
  fi
  if [[ -n $(git status --porcelain) ]]; then
    echo "auto: the run left uncommitted changes; stopping (log: $log)"
    return 1
  fi
  if [[ $after == "$before" ]]; then
    echo "auto: the run made no commit; stopping (log: $log)"
    return 1
  fi
}

if ((jobs <= 1)); then
  for ((i = 1; i <= n; i++)); do
    unit_here "$i/$n" || break
  done
  exit 0
fi

# --- Parallel: units in slots ---

slots=${MUDWRIGHT_SLOTS:-$(dirname "$root")/$(basename "$root")-slots}
state="$(git rev-parse --path-format=absolute --git-common-dir)/mudwright"
lock="$state/land.lock" # held by tools/land.sh while it moves main
mkdir -p "$state/claims" "$state/landed"
rm -f "$state"/claims/* # an earlier batch's claims are stale
trap 'rm -f "$state"/claims/*' EXIT
export MUDWRIGHT_BATCH=$$ # claims of a batch whose process is gone don't count
git worktree prune

unlanded() { [[ -n $(git rev-list "main..slot/$1" 2>/dev/null) ]]; }
slot_dirty() {
  [[ -n $(git -C "$slots/$1" status --porcelain) ]] ||
    git -C "$slots/$1" rev-parse -q --verify CHERRY_PICK_HEAD >/dev/null
}

# prepare_slot <k>: the slot's worktree, clean and on branch slot/<k> at main; made on first use.
prepare_slot() {
  local k=$1 dir="$slots/$1"
  if unlanded "$k" || git rev-parse -q --verify "refs/land/slot-$k" >/dev/null; then
    echo "auto: branch slot/$k has commits that aren't on main; land or remove them; stopping"
    return 1
  fi
  if [[ ! -d $dir ]]; then
    echo "auto: making slot $k in $dir, with a copy of target/'s compiled dependencies"
    mkdir -p "$slots"
    git worktree add -q -B "slot/$k" "$dir" main || return 1
    if [[ -d target/debug ]]; then
      mkdir -p "$dir/target/debug"
      cp -a target/debug/deps target/debug/build target/debug/.fingerprint "$dir/target/debug/"
    fi
    [[ -f .claude/settings.local.json ]] && cp .claude/settings.local.json "$dir/.claude/"
  fi
  if slot_dirty "$k"; then
    echo "auto: slot $k ($dir) has uncommitted changes or an unfinished landing; stopping"
    return 1
  fi
  git -C "$dir" checkout -q -B "slot/$k" main && rm -f "$state/landed/$k"
}

declare -A pid=() label=() log=()

# finish_slot <k> <exit code>: report a slot's unit, landing its commits if it didn't; returns 1
# when the batch must stop.
finish_slot() {
  local k=$1 rc=$2 dir="$slots/$1" sum commit="no commit" from to count
  local landlog="impl/runs/land-slot$1.out"
  if unlanded "$k" && ! slot_dirty "$k"; then
    # It committed but didn't land (out of budget, say): land it now, or give up on a conflict.
    if ! (cd "$dir" && tools/land.sh) >"$landlog" 2>&1; then
      (cd "$dir" && tools/land.sh --abort) >>"$landlog" 2>&1
    fi
  fi
  rm -f "$state/claims/$k"
  sum=$(summary "${log[$k]}")
  if [[ -s $state/landed/$k ]]; then
    read -r from to <"$state/landed/$k"
    commit=$(git log --reverse --format=%s "$from..$to" | head -n 1)
    count=$(git rev-list --count "$from..$to")
    ((count > 1)) && commit+=" +$((count - 1)) more"
  fi
  echo "auto: run ${label[$k]}: $sum ($commit)"
  if ((rc != 0)); then
    echo "auto: claude exited with code $rc in slot $k; stopping (log: ${log[$k]})"
    return 1
  fi
  if slot_dirty "$k"; then
    echo "auto: the run left uncommitted changes or an unfinished landing in slot $k ($dir); stopping (log: ${log[$k]})"
    return 1
  fi
  if unlanded "$k"; then
    echo "auto: the run left commits that aren't on main, on branch slot/$k; stopping (log: ${log[$k]}, landing: $landlog)"
    return 1
  fi
  if [[ ! -s $state/landed/$k ]]; then
    [[ $sum == *"UNIT nothing free"* ]] && return 0
    echo "auto: the run made no commit; stopping (log: ${log[$k]})"
    return 1
  fi
}

started=0 stopping=0 waiting=0
while :; do
  # Start units while slots are free.
  while ((!stopping && !waiting && started < n && ${#pid[@]} < jobs)); do
    if [[ -e impl/STOP ]]; then
      echo "auto: impl/STOP exists; stopping"
      stopping=1
      break
    fi
    # Under the landing lock, so a landing doesn't change files while they are read.
    if [[ -n $(flock "$lock" git status --porcelain) ]]; then
      echo "auto: working tree not clean; stopping"
      stopping=1
      break
    fi
    if ! next=$(flock "$lock" python3 tools/trace.py next 2>&1); then
      printf 'auto: `just trace next` failed; stopping\n%s\n' "$next"
      stopping=1
      break
    fi
    next=${next%%$'\n'*}
    case $next in
      "nothing left")
        echo "auto: nothing left; stopping"
        stopping=1
        break
        ;;
      WAIT*) # every open requirement is claimed: wait for a unit to finish
        if ((${#pid[@]} == 0)); then
          echo "auto: $next, but no unit runs; stopping"
          stopping=1
        fi
        waiting=1
        break
        ;;
      CLOSE*) # a milestone close runs alone, in this checkout, once no unit runs
        if ((${#pid[@]})); then
          waiting=1
          break
        fi
        started=$((started + 1))
        unit_here "$started/$n" || stopping=1
        continue
        ;;
    esac
    for ((k = 1; k <= jobs; k++)); do
      [[ -z ${pid[$k]:-} ]] && break
    done
    if ! prepare_slot "$k"; then
      stopping=1
      break
    fi
    started=$((started + 1))
    label[$k]="$started/$n (slot $k)"
    log[$k]="impl/runs/$(date +%Y%m%d-%H%M%S)-slot$k.json"
    claude_unit "$slots/$k" "$root/${log[$k]}" "$k" &
    pid[$k]=$!
  done
  ((${#pid[@]})) || break
  wait -n -p done_pid "${pid[@]}"
  rc=$?
  for k in "${!pid[@]}"; do
    [[ ${pid[$k]} == "$done_pid" ]] && break
  done
  unset "pid[$k]"
  waiting=0
  finish_slot "$k" "$rc" || stopping=1
done
