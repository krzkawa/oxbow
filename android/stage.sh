#!/usr/bin/env bash
# One stage of the Android engine build. A free GitHub machine stops after six
# hours, so the build runs as a chain of stages that hand over the out folder.
#   stage.sh <arm64|x64> <work folder> <minutes to compile>
# Reads <work>/out.tar.zst if it is there. Writes it again if unfinished, and
# <work>/Oxbow.apk plus <work>/out.tar.zst when finished.
set -euo pipefail
cpu=$1 work=$2 minutes=$3
here=$(cd "$(dirname "$0")" && pwd)
. "$here/engine.env"
export PATH="$work/depot_tools:$PATH" DEPOT_TOOLS_UPDATE=0 LC_ALL=C
mkdir -p "$work" && cd "$work"

if [ ! -d depot_tools ]; then
  git clone -q --depth 1 https://chromium.googlesource.com/chromium/tools/depot_tools.git
  "$PWD/depot_tools/ensure_bootstrap"
fi

retry() {
  local n
  for n in 1 2 3 4; do "$@" && return; sleep $((n * 60)); done
  return 1
}

if [ ! -d src ]; then
  cat > .gclient <<G
solutions = [{"name": "src", "url": "https://chromium.googlesource.com/chromium/src.git", "managed": False, "custom_deps": {}, "custom_vars": {}}]
target_os = ["android"]
G
  mkdir src && git -C src init -q
  git -C src remote add origin https://chromium.googlesource.com/chromium/src.git
  retry git -C src fetch -q --depth 1 --no-tags origin "refs/tags/$CHROMIUM_VERSION"
  git -C src checkout -q FETCH_HEAD
  retry gclient sync --no-history --nohooks --jobs 8
  src/build/install-build-deps.sh --no-prompt > deps.log 2>&1 || { tail -50 deps.log; exit 1; }
  retry gclient runhooks
  # History isn't needed any more, and disk space is short.
  find src -mindepth 2 -name .git -prune -exec rm -rf {} +
fi

cd src
# Every stage checks the source out again. Ninja goes by file dates, so give
# unchanged files one fixed old date.
find . -path ./out -prune -o \( -type f -o -type l \) -exec touch -h -d '2020-01-01' {} +
# Files that Oxbow changes are as old as the latest change to them.
stamp=$(git -C "$here" log -1 --format=%cI -- patches files ../crates/shields ../crates/shields-android)
"$here/apply.sh" "$PWD" "$stamp"

# Built by android/shields.sh. Chromium's build only packs it.
install -D "$here/../target/liboxbow_shields.so" oxbow/liboxbow_shields.so
touch -d "$stamp" oxbow/liboxbow_shields.so

if [ -f "$work/out.tar.zst" ]; then
  tar -I 'zstd -T0' -xf "$work/out.tar.zst"
  rm "$work/out.tar.zst"
fi
mkdir -p out/oxbow
{ cat "$here/args.gn"; echo "target_cpu = \"$cpu\""; } > args.new
# Rewriting args.gn with the same text would still change its date.
cmp -s args.new out/oxbow/args.gn && rm args.new || mv args.new out/oxbow/args.gn
gn gen out/oxbow
df -h .

status=0
timeout -s INT "${minutes}m" ninja -k 0 -C out/oxbow chrome_public_apk > ninja.log 2>&1 || status=$?
grep -E '^\[|FAILED|error:' ninja.log | tail -40 || true
if [ $status -eq 0 ]; then
  cp out/oxbow/apks/ChromePublic.apk "$work/Oxbow.apk"
elif [ $status -ne 124 ]; then
  grep -A40 -m3 FAILED ninja.log || tail -80 ninja.log
fi
du -sh out
tar -I 'zstd -T0 -3' --format=posix -cf "$work/out.tar.zst" --exclude='*.apk' out
ls -la "$work"
# 124 only means that time ran out: the next stage goes on.
[ $status -eq 0 ] || [ $status -eq 124 ]
