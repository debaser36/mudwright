#!/usr/bin/env bash
# ENG-PHYS-001: no rapier, parry, or Recast wrapper type appears in the physics crate's public
# API. Runs in the nightly shell that flake.nix keeps for this check alone:
#   nix develop .#public-api --command tools/public-api.sh
set -euo pipefail
cd "$(dirname "$0")/.."

# A target directory of its own, so the nightly build never invalidates the stable one.
export CARGO_TARGET_DIR=target/public-api
api=$(cargo public-api --package mudwright-physics --simplified 2>&1) || {
    echo "$api" | tail -n 60
    exit 1
}
leaks=$(grep -E '\b(rapier3d|parry3d|mudwright_navigation)::' <<<"$api" || true)
if [[ -n "$leaks" ]]; then
    echo "The physics crate's public API names rapier, parry, or Recast wrapper types:"
    echo "$leaks"
    exit 1
fi
echo "public-api: ok ($(wc -l <<<"$api") public items in mudwright-physics)"
