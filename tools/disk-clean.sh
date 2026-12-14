#!/usr/bin/env bash
# Frees disk space when the disk holding target/ is more than DISK_LIMIT percent used
# (default 80). First it deletes target/debug/incremental, the incremental-compilation
# caches, which pile up stale sessions and cost only a slower next build; if the disk is
# still above the limit, it runs `cargo clean`, so the next build starts from nothing.
# Prints nothing while the disk is under the limit, else one line per step it took.
set -uo pipefail
cd "$(dirname "$0")/.." || exit 1
limit=${DISK_LIMIT:-80}

used() {
  df -P "${1:-.}" | awk 'NR == 2 { sub("%", "", $5); print $5 }'
}

[[ -d target ]] || exit 0
before=$(used target)
((before > limit)) || exit 0

if [[ -d target/debug/incremental ]]; then
  rm -rf target/debug/incremental
  echo "disk-clean: disk ${before}% used, over ${limit}%: deleted target/debug/incremental, now $(used target)%"
fi
now=$(used target)
if ((now > limit)); then
  cargo clean --quiet || exit 1
  echo "disk-clean: disk still ${now}% used: ran cargo clean, now $(used .)%"
fi
