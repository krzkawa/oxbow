#!/usr/bin/env bash
# Prints a picture of the toolbar on a settings page into the log, as base64.
# Usage: xvfb-run -a tests/toolbar.sh <path to oxbow>
set -euo pipefail
profile=$(mktemp -d)
OXBOW_PROFILE=$profile "$1" --no-proxy-server --url=chrome://settings/help > "$profile/log" 2>&1 &
trap 'kill $!' EXIT
sleep 12
import -window root "$profile/all.png"
convert "$profile/all.png" -crop 1060x260+0+0 +repage -colors 64 "$profile/bar.png"
echo "toolbar-picture $(base64 -w0 "$profile/bar.png")"
