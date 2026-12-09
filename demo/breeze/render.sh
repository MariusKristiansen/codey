#!/bin/sh
# Renders breeze's screenshots and mockup pictures for the demo video into
# shots/ and mockups/ (needs google-chrome and ImageMagick).
set -e
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
shot() { # page out [width]
    google-chrome --headless=new --disable-gpu --hide-scrollbars --force-device-scale-factor=2 \
        --blink-settings=preferredColorScheme=0 --window-size="${3:-360}",640 --screenshot="$tmp/s.png" "file://$1" >/dev/null 2>&1
    magick "$tmp/s.png" -fuzz 2% -trim +repage -bordercolor '#10151c' -border 32 "$2"
}
mkdir -p "$here/shots"
shot "$here/before/index.html" "$here/shots/before.png"
shot "$here/after/index.html" "$here/shots/after.png"
cp -r "$here/after" "$tmp/bigger"
sed -i 's/font-size: 56px/font-size: 72px/' "$tmp/bigger/src/card.css"
shot "$tmp/bigger/index.html" "$here/shots/bigger.png"
for k in a b c; do shot "$here/mockups/$k.html" "$here/mockups/$k.png" 320; done
size=$(magick identify -format '%wx%h' "$here/shots/bigger.png")
for k in before after; do
    magick "$here/shots/$k.png" -background '#10151c' -gravity north -extent "$size" "$here/shots/$k.png"
done
h=$(magick identify -format '%h' "$here/shots/bigger.png")
for k in before bigger; do
    magick "$here/shots/$k.png" -background '#10151c' -gravity north -extent "x$h" \
        -gravity south -splice 0x44 -fill '#c9d1db' -pointsize 30 -annotate +0+8 "$( [ $k = before ] && echo before || echo after )" "$tmp/$k-l.png"
done
magick "$tmp/before-l.png" "$tmp/bigger-l.png" +append "$here/shots/before-after.png"
rm -rf "$tmp"
echo rendered
