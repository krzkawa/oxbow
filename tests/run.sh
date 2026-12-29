#!/bin/bash
# Runs the browser against the test site and compares what the extensions report.
cd "$(dirname "$0")/.."
python=$(command -v python3 || command -v python)
"$python" tests/serve.py & server=$!
trap 'kill $server' EXIT
for _ in $(seq 100); do curl -s -o /dev/null http://127.0.0.1:8123/ && break; sleep 0.2; done
work=$(mktemp -d)
screen=(); command -v xvfb-run >/dev/null && screen=(xvfb-run -a -s "-screen 0 1280x800x24")
"${screen[@]}" "${OXBOW:-target/debug/oxbow-servo}" --verbose --profile="$work/profile" \
  --load-extension=tests/mv3,tests/mv2 --screenshot="${SHOT:-$work/shot.png}" --after="${AFTER:-12}" \
  "http://127.0.0.1:8123/" > "$work/out.txt" 2>&1 & browser=$!
( sleep $((${AFTER:-12} + 60)); kill $browser 2>/dev/null ) &
wait $browser
grep -oE '(T|PAGE) [a-zA-Z0-9.]+=.*' "$work/out.txt" | tr -d '\r' | sort -u > "$work/got.txt"
sort -u tests/expected.txt | diff - "$work/got.txt" && echo "all $(wc -l < "$work/got.txt") checks pass"
code=$?
[ $code = 0 ] || { echo "--- log"; grep -vE ' (T|PAGE) ' "$work/out.txt" | tail -40; }
exit $code
