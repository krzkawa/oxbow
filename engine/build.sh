#!/usr/bin/env bash
# Builds Oxbow's own CEF engine: the stock version plus the patches in this
# folder. Not needed for a normal build of the browser.
#
# Usage: engine/build.sh <x64|arm64> <work folder>
# Runs on Linux and macOS, for the system it runs on. Needs 100 GB or more of
# free disk, 32 GB of memory, and many hours. On Linux, run check.sh first.
set -euo pipefail

arch=${1:?x64 or arm64}
mkdir -p "${2:?work folder}"
work=$(cd "$2" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
[[ $arch == x64 || $arch == arm64 ]] || { echo "unknown chip: $arch" >&2; exit 1; }

. "$here/engine.env"

# The sysroot is a fixed old Debian, so the engine also runs on older systems.
export GN_DEFINES="is_official_build=true use_sysroot=true"
curl -fsSL -o "$work/automate-git.py" \
  "https://raw.githubusercontent.com/chromiumembedded/cef/$checkout/tools/automate/automate-git.py"

automate() {
  python3 "$work/automate-git.py" --download-dir="$work" --branch=$branch \
    --checkout=$checkout --no-chromium-history --"$arch"-build "$@"
}

src=$work/chromium/src
[[ -d $src/cef ]] || automate --no-build --no-distrib

if [[ $(uname -s) == Linux ]] && ! "$src/build/install-build-deps.sh" --quick-check; then
  echo "Packages are missing. Run this, then start again:" >&2
  echo "  sudo $src/build/install-build-deps.sh" >&2
  exit 1
fi

for patch in "$here"/*.patch; do
  if git -C "$src" apply --reverse --check "$patch" 2>/dev/null; then
    echo "already applied: $(basename "$patch")"
  else
    git -C "$src" apply "$patch"
  fi
done

automate --no-update --no-debug-build --force-build --force-distrib \
  --minimal-distrib-only --no-distrib-docs
"$here/pack.sh" "$src"/cef/binary_distrib/*_minimal "$work/engine"
