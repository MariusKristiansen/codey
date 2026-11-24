#!/usr/bin/env bash
# Hot-reload the codey extension into the running session, no logout.
#
# Copies src/ to build/<id>/ (a fresh module URL, so GNOME Shell's module cache
# misses) and points build/CURRENT at it, then disables and enables the
# extension.
#
# Still needs a login: changes to extension.js (the loader) or metadata.json.
set -euo pipefail
repo="$(cd "$(dirname "$0")/.." && pwd)"
uuid="codey@rlunder"
cd "$repo"

for f in src/*.js; do
    node --check --input-type=module < "$f" || { echo "syntax error in $f" >&2; exit 1; }
done

id="$(date +%s%N)"
mkdir -p build
cp -r src "build/$id"
echo "$id" > build/CURRENT.tmp
mv build/CURRENT.tmp build/CURRENT

# Keep the newest three builds.
ls -1d build/[0-9]* | sort -r | tail -n +4 | xargs -r rm -rf

if ! gnome-extensions info "$uuid" 2>/dev/null | grep -q 'State: ACTIVE'; then
    echo "build $id staged; $uuid is not active in this session (loads at next login)"
    exit 0
fi

since="$(date '+%Y-%m-%d %H:%M:%S')"
# Back-to-back disable/enable gets coalesced by the shell and leaves the
# extension INACTIVE, so give it a moment between the two and verify.
gnome-extensions disable "$uuid"
sleep 1
gnome-extensions enable "$uuid"
for _ in 1 2 3 4 5 6; do
    sleep 0.5
    gnome-extensions info "$uuid" | grep -q 'State: ACTIVE' && break
done
if ! gnome-extensions info "$uuid" | grep -q 'State: ACTIVE'; then
    echo "build $id staged, but $uuid did not come back ACTIVE; try: gnome-extensions enable $uuid" >&2
    exit 1
fi

# Only errors that involve codey: JS ERROR blocks whose stack mentions it,
# and the loader's own "failed to load".
sleep 1
errors="$(journalctl --user --since "$since" -o cat _COMM=gnome-shell 2>/dev/null |
    grep -A8 'JS ERROR' | grep -B8 "$uuid" || true)"
errors+="$(journalctl --user --since "$since" -o cat _COMM=gnome-shell 2>/dev/null |
    grep -A6 'codey: failed to load' || true)"
if [ -n "$errors" ]; then
    echo "reloaded build $id, but the journal has codey errors:" >&2
    echo "$errors" >&2
    exit 1
fi
echo "reloaded build $id"
