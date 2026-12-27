#!/usr/bin/env bash
# Tells whether this Linux PC can build the engine. Changes nothing.
#
# Usage: engine/check.sh [folder the build will live in]
set -uo pipefail

folder=${1:-$PWD}
problems=0
report() { # <ok?> <what> <advice>
  if [[ $1 == yes ]]; then echo "ok    $2"; else echo "FIX   $2: $3"; problems=$((problems + 1)); fi
}
is() { if "$@" >/dev/null 2>&1; then echo yes; else echo no; fi; }

[[ $(uname -s) == Linux ]] || { echo "This check is for Linux."; exit 1; }
report "$(is test "$(uname -m)" = x86_64)" "chip: $(uname -m)" "needs an x86_64 PC"

free=$(df -Pk "$folder" | awk 'NR==2 {print int($4 / 1024 / 1024)}')
report "$(is test "$free" -ge 120)" "free disk in $folder: $free GiB" "needs 120 GiB, better 150"

memory=$(awk '/^MemTotal/ {m=$2} /^SwapTotal/ {s=$2} END {print int((m + s) / 1024 / 1024)}' /proc/meminfo)
report "$(is test "$memory" -ge 30)" "memory with swap: $memory GiB" "needs about 32 GiB, add swap"

type=$(stat -f -c %T "$folder")
report "$(is test "$type" != ntfs -a "$type" != fuseblk -a "$type" != msdos)" "disk format: $type" \
  "use a Linux disk such as ext4 or btrfs, not a Windows one"

for tool in git curl python3 lsb_release xz; do
  report "$(is command -v $tool)" "$tool" "install it"
done

# shellcheck source=/dev/null
. /etc/os-release
case "$ID:${VERSION_CODENAME:-}" in
  ubuntu:focal | ubuntu:jammy | ubuntu:noble | ubuntu:resolute | debian:*) known=yes ;;
  *) known=no ;;
esac
report $known "system: ${PRETTY_NAME:-$ID}" \
  "Chromium's package installer knows only Debian and Ubuntu LTS, so build in an Ubuntu 24.04 container"

echo
if ((problems)); then echo "$problems to fix before building."; exit 1; fi
echo "Ready to build."
