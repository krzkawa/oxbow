#!/usr/bin/env bash
# One stage of the engine build on GitHub. A free machine there stops after six
# hours, so the build runs as a chain of stages that hand over the out folder.
#
# Usage: engine/stage.sh <x64|arm64> <work folder> <minutes to compile>
# Reads <work>/out.tar.zst if it is there and always writes it again. Writes
# <work>/engine, ready to use as CEF_PATH, once the build is finished.
set -euo pipefail
arch=$1 work=$2 minutes=$3
here=$(cd "$(dirname "$0")" && pwd)
. "$here/engine.env"
mkdir -p "$work" && cd "$work"
export LC_ALL=C PATH="$work/depot_tools:$PATH"

# Like the stock engine, but without link-time optimisation and what depends
# on it, which need far more memory than these machines have.
out=Release_GN_$arch
export GN_OUT_CONFIGS=$out
export GN_DEFINES="is_official_build=true use_sysroot=true use_thin_lto=false is_cfi=false chrome_pgo_phase=0 symbol_level=0 blink_symbol_level=0 v8_symbol_level=0 use_siso=false use_remoteexec=false treat_warnings_as_errors=false"

curl -fsSL --retry 5 -o automate-git.py \
  "https://raw.githubusercontent.com/chromiumembedded/cef/$checkout/tools/automate/automate-git.py"
fetch() {
  rm -rf chromium
  python3 automate-git.py --download-dir="$work" --branch=$branch \
    --checkout=$checkout --no-chromium-history --"$arch"-build \
    --no-build --no-distrib > fetch.log 2>&1
}
fetch || { tail -40 fetch.log; sleep 120; fetch; } || { tail -60 fetch.log; exit 1; }
export DEPOT_TOOLS_UPDATE=0

src=$work/chromium/src
"$src/build/install-build-deps.sh" --no-prompt --no-chromeos-fonts > deps.log 2>&1 ||
  { tail -50 deps.log; exit 1; }

# System libraries for the chip that the engine is for.
"$src/build/linux/sysroot_scripts/install-sysroot.py" --arch="$arch"
strip=strip
if [[ $arch == arm64 ]]; then
  sudo apt-get install -y binutils-aarch64-linux-gnu > /dev/null
  strip=aarch64-linux-gnu-strip
fi

# Applies CEF's own patches and writes the build files.
(cd "$src/cef" && python3 tools/gclient_hook.py) > hook.log 2>&1 || { tail -60 hook.log; exit 1; }
for patch in "$here"/*.patch; do git -C "$src" apply "$patch"; done

# History isn't needed any more, except CEF's, which its version comes from.
find "$src" -mindepth 2 -name .git -not -path "$src/cef/.git" -prune -exec rm -rf {} +

cd "$src"
# Every stage checks the source out again. Ninja goes by file dates, so give
# unchanged files one fixed old date, and Oxbow's changes their real one.
find . -path ./out -prune -o \( -type f -o -type l \) -exec touch -h -d '2020-01-01' {} +
stamp=$(git -C "$here" log -1 --format=%cI -- '*.patch')
sed -n 's|^+++ b/||p' "$here"/*.patch | sort -u | xargs -d '\n' touch -d "$stamp"

if [[ -f $work/out.tar.zst ]]; then
  cp "out/$out/args.gn" "$work/args.gn"
  rm -rf out
  tar -I 'zstd -T0' -xf "$work/out.tar.zst"
  rm "$work/out.tar.zst"
  # Writing the same text again would still change the date.
  cmp -s "$work/args.gn" "out/$out/args.gn" || cp "$work/args.gn" "out/$out/args.gn"
fi
gn gen "out/$out"
cat "out/$out/args.gn"
df -h .

# Oxbow's own C++ files first, so a mistake there shows within the first stage
# and not hours later.
end=$((SECONDS + minutes * 60))
mapfile -t ours < <(sed -n 's|^+++ b/\(.*\.cc\)$|../../\1^|p' "$here"/*.patch | sort -u)
status=0
timeout -s INT "${minutes}m" ninja -k 0 -C "out/$out" "${ours[@]}" > "$work/ours.log" 2>&1 || status=$?
if [[ $status -ne 0 && $status -ne 124 ]]; then
  grep -A60 FAILED "$work/ours.log" | head -300 || tail -80 "$work/ours.log"
  exit 1
fi

status=0
timeout -s INT "$((end > SECONDS ? end - SECONDS : 1))s" ninja -k 0 -C "out/$out" cefclient chrome_sandbox \
  > "$work/ninja.log" 2>&1 || status=$?
grep -E '^\[|FAILED|error:' "$work/ninja.log" | tail -20 || true
if [[ $status -eq 0 ]]; then
  (cd cef/tools && python3 make_distrib.py --output-dir="$work/distrib" \
    --allow-partial --ninja-build --"$arch"-build --minimal --no-docs --no-archive --no-symbols)
  "$strip" --strip-unneeded "$work"/distrib/*_minimal/Release/*.so*
  "$here/pack.sh" "$work"/distrib/*_minimal "$work/engine"
elif [[ $status -ne 124 ]]; then
  grep -A40 -m3 FAILED "$work/ninja.log" || tail -80 "$work/ninja.log"
fi
du -sh out
tar -I 'zstd -T0 -3' --format=posix -cf "$work/out.tar.zst" out
ls -la "$work"
# 124 only means that time ran out: the next stage goes on.
[[ $status -eq 0 || $status -eq 124 ]]
