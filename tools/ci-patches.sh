#!/usr/bin/env bash
# CI only: make Cargo take the crates patched in from third_party/ from a copy outside the
# repository, so the build cache holds. The cache action drops what was built from inside the
# repository, and Cargo rebuilds a path dependency whose files are newer than its build, as a
# fresh checkout's always are; every crate above `profiling` (wgpu, rapier, egui) followed.
# The copy's path holds the hash of its content, so changed sources never meet an old build.
set -euo pipefail
cd "$(dirname "$0")/.."
name=profiling
copy=$HOME/patched/$name-$(git rev-parse "HEAD:third_party/$name")
rm -rf "$copy"
mkdir -p "$(dirname "$copy")"
cp -r "third_party/$name" "$copy"
find "$copy" -exec touch -d 2020-01-01 {} +
# Cargo on Windows doesn't know Git Bash's paths.
if command -v cygpath >/dev/null; then copy=$(cygpath -m "$copy"); fi
printf '[patch.crates-io]\n%s = { path = "%s" }\n' "$name" "$copy" >>"${CARGO_HOME:-$HOME/.cargo}/config.toml"
echo "$name is built from $copy"
