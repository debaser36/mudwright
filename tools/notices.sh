#!/usr/bin/env bash
# Write THIRD-PARTY-NOTICES.txt: every Rust dependency's license (cargo-about, about.toml),
# then the third-party parts cargo doesn't know about: vendored C++ code, a ported shader,
# the built-in font, and Unicode test data. The file's last line is a hash of its inputs; with --check, fail
# when the inputs changed since the file was written, without running cargo-about.
set -euo pipefail
cd "$(dirname "$0")/.."
out=THIRD-PARTY-NOTICES.txt
extra=(
  "Recast Navigation (crates/navigation/vendor/recastnavigation), Zlib"
  crates/navigation/vendor/recastnavigation/License.txt
  "AMD FidelityFX Super Resolution 1 (ported to WGSL in crates/render), MIT"
  tools/notices/fsr1.txt
  "Source Sans 3 (the built-in font, crates/ui/fonts), SIL Open Font License 1.1"
  crates/ui/fonts/OFL.txt
  "Unicode line break test data (crates/ui/testdata, used only by tests), Unicode License v3"
  crates/ui/testdata/UNICODE-LICENSE.txt
)
stamp="inputs: $(cat Cargo.lock about.toml tools/notices/about.hbs tools/notices.sh \
  "${extra[1]}" "${extra[3]}" "${extra[5]}" "${extra[7]}" | sha256sum | cut -c1-16)"

if [[ ${1:-} == --check ]]; then
  if [[ "$(tail -n 1 "$out" 2>/dev/null)" != "$stamp" ]]; then
    echo "notices: $out is out of date (a dependency or notice changed); run just notices"
    exit 1
  fi
  exit 0
fi

tmp=$(mktemp)
trap 'rm -f "$tmp"' EXIT
cargo about generate --locked --fail -c about.toml tools/notices/about.hbs >"$tmp"
for ((i = 0; i < ${#extra[@]}; i += 2)); do
  printf '================================================================================\n%s\n' "${extra[i]}"
  printf -- '--------------------------------------------------------------------------------\n'
  cat "${extra[i + 1]}"
  printf '\n'
done >>"$tmp"
echo "$stamp" >>"$tmp"
cp "$tmp" "$out"
