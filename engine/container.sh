#!/usr/bin/env bash
# Runs engine/build.sh inside Ubuntu, for systems such as Arch and CachyOS.
# Needs podman, and no root: `sudo pacman -S podman` on Arch-based systems.
#
# Usage: engine/container.sh <x64|arm64> <work folder>
set -euo pipefail

arch=${1:?x64 or arm64}
mkdir -p "${2:?work folder}"
work=$(cd "$2" && pwd)
here=$(cd "$(dirname "$0")" && pwd)

podman build -t oxbow-engine -f "$here/Containerfile" "$here"
# keep-id makes the files in the work folder belong to you.
exec podman run --rm --init --userns=keep-id --pids-limit=-1 \
  --security-opt label=disable -e HOME=/work/home \
  -v "$here:/engine:ro" -v "$work:/work" \
  oxbow-engine bash -c 'mkdir -p "$HOME" && exec /engine/build.sh "$1" /work' _ "$arch"
