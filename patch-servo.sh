#!/bin/bash
# Puts our copies of three Servo crates into patched/: the released sources plus patches/*.patch.
set -euo pipefail
cd "$(dirname "$0")"
VERSION=0.9.0
rm -rf patched
mkdir patched
while read -r name sum; do
  file="patched/$name.crate"
  curl -fsSL --retry 3 -o "$file" "https://static.crates.io/crates/$name/$name-$VERSION.crate"
  if command -v sha256sum >/dev/null; then real=$(sha256sum "$file"); else real=$(shasum -a 256 "$file"); fi
  [ "${real%% *}" = "$sum" ] || { echo "$file has the wrong checksum"; exit 1; }
  tar -xzf "$file" -C patched
  mv "patched/$name-$VERSION" "patched/$name"
  rm "$file"
  # Run from a scratch repository, because git apply skips files that the enclosing one ignores.
  (cd "patched/$name" && git init -q && git apply --whitespace=nowarn "../../patches/$name.patch" && rm -rf .git)
done <<'SUMS'
servo-url 5d995d7513dccbd74b349a53b311f4c69184b0d36140b461d53bc8c5b0473ce7
servo-net 4e4a81cdfd98a2462d0aa61223048c4a33cced3839b14f63034b988c8173456f
servo-script 3fc8f877264cb7ff9371003223bbca36fee826d06a0c5937c930af57f3c95208
SUMS
echo "patched/ is ready"
