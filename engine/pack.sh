#!/usr/bin/env bash
# Turns CEF's own package folder into the layout that cef-rs accepts as
# CEF_PATH. Without archive.json, cef-rs quietly downloads the stock engine.
#
# Usage: engine/pack.sh <cef_binary_..._minimal folder> <new folder>
set -euo pipefail
from=${1:?package folder} to=${2:?new folder}
[[ -d $from/Release ]] || { echo "not a CEF package: $from" >&2; exit 1; }
[[ ! -e $to ]] || { echo "already there: $to" >&2; exit 1; }

mkdir -p "$to"
cp -a "$from"/Release/. "$to"
# macOS keeps the resources inside the framework.
[[ ! -d $from/Resources ]] || cp -a "$from"/Resources/. "$to"
cp -a "$from"/{CMakeLists.txt,cmake,include,libcef_dll,CREDITS.html} "$to"
printf '{"type": "minimal", "name": "%s.tar.bz2", "sha1": ""}\n' \
  "$(basename "$from")" > "$to/archive.json"
