#!/usr/bin/env bash
# Puts Oxbow's changes on a Chromium checkout: apply.sh <src> <date>
# Changed files get <date>, so that the build sees them as new just once.
set -euo pipefail
src=$1 stamp=$2
here=$(cd "$(dirname "$0")" && pwd)
shopt -s nullglob
for patch in "$here"/patches/*.patch; do
  echo "$(basename "$patch")"
  (cd "$src" && git apply --whitespace=nowarn "$patch")
  sed -n 's|^+++ b/||p' "$patch" | while read -r f; do touch -d "$stamp" "$src/$f"; done
done
if [ -d "$here/files" ]; then
  (cd "$here/files" && find . -type f -print0) | while IFS= read -r -d '' f; do
    install -D -m 644 "$here/files/$f" "$src/$f"
    touch -d "$stamp" "$src/$f"
  done
fi
