#!/usr/bin/env bash
# Land a slot's commits on main, for units of a parallel batch (tools/auto.sh): put them on top
# of the current main, run the gate on the result, and fast-forward main in the checkout that
# has it. Runs in a slot worktree (branch slot/<k>), one landing at a time, so main can't move
# while the gate runs.
#
# Usage: land.sh          land, or go on with a landing whose conflicts are resolved
#        land.sh --abort  give up: the branch goes back to the commits it had before landing
#
# On a conflict it stops with the cherry-pick in progress: edit the files to keep both sides'
# work, `git add` them, and run it again. On a failing gate: fix it, commit, and run it again.
set -uo pipefail
cd "$(git rev-parse --show-toplevel)" || exit 1

branch=$(git symbolic-ref -q --short HEAD)
if [[ ! $branch =~ ^slot/([0-9]+)$ ]]; then
  echo "land: run this in a slot worktree, on branch slot/<k>, not on ${branch:-a detached HEAD}"
  exit 1
fi
k=${BASH_REMATCH[1]}
state="$(git rev-parse --path-format=absolute --git-common-dir)/mudwright"
saved="refs/land/slot-$k" # the branch as it was before this landing began
mkdir -p "$state/landed"

picking() { git rev-parse -q --verify CHERRY_PICK_HEAD >/dev/null; }
conflicts() {
  echo "land: conflict while putting your commits on top of main, in:"
  git diff --name-only --diff-filter=U | sed 's/^/  /'
  echo "Edit them to keep both main's work and yours, \`git add\` them, and run \`just land\` again."
  echo "Your commits as they were before landing: $(git rev-parse --short "$saved")."
}
pick_failed() { # pick_failed <git output>
  if picking; then
    conflicts
  else
    printf 'land: git cherry-pick failed:\n%s\n' "$1"
  fi
  exit 1
}

exec 9>"$state/land.lock"
flock 9

if [[ ${1:-} == --abort ]]; then
  picking && git cherry-pick --abort
  if git rev-parse -q --verify "$saved" >/dev/null; then
    git checkout -q -f -B "$branch" "$saved" && git update-ref -d "$saved"
  fi
  echo "land: gave up; $branch is at $(git log -1 --format='%h %s')"
  exit 0
fi

main_dir=$(git worktree list --porcelain |
  awk '/^worktree /{ w = substr($0, 10) } $0 == "branch refs/heads/main" { print w }')
if [[ -z $main_dir ]]; then
  echo "land: no worktree has main checked out"
  exit 1
fi

# Go on with a landing that stopped on a conflict.
if picking; then
  if [[ -n $(git diff --name-only --diff-filter=U) ]]; then
    conflicts
    exit 1
  fi
  out=$(GIT_EDITOR=true git cherry-pick --continue 2>&1) || pick_failed "$out"
elif [[ -n $(git status --porcelain) ]]; then
  echo "land: the working tree has uncommitted changes; commit or remove them first"
  exit 1
fi

nothing_to_land() {
  [[ -n $(git rev-list main..HEAD) ]] && return
  git update-ref -d "$saved" 2>/dev/null
  echo "land: nothing to land; main has every change of $branch"
  exit 0
}
nothing_to_land

# Main moved since the unit started (or since the last try): put the unit's commits on top of it.
if ! git merge-base --is-ancestor main HEAD; then
  git rev-parse -q --verify "$saved" >/dev/null || git update-ref "$saved" HEAD
  head=$(git rev-parse HEAD)
  git checkout -q -B "$branch" main || exit 1
  out=$(git cherry-pick --empty=drop "main..$head" 2>&1) || pick_failed "$out"
  nothing_to_land
fi

if ! command -v just >/dev/null 2>&1; then
  echo "land: run it in the dev shell, as \`just land\`"
  exit 1
fi
if ! just gate; then
  echo "land: \`just gate\` fails with your commits on top of main. Fix it, commit, and run \`just land\` again."
  exit 1
fi
if [[ -n $(git -C "$main_dir" status --porcelain) ]]; then
  echo "land: the main checkout ($main_dir) has uncommitted changes, so main can't move; nothing landed"
  exit 1
fi
old=$(git rev-parse main)
git -C "$main_dir" merge -q --ff-only "$branch" || exit 1
git update-ref -d "$saved" 2>/dev/null
echo "$old $(git rev-parse main)" >>"$state/landed/$k"
echo "land: main is at $(git log -1 --format='%h %s' main), with $(git rev-list --count "$old..main") commit(s) from $branch"
