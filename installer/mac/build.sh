#!/bin/bash
# Makes the app for macOS, and the disk image it is downloaded in.
#
#   installer/mac/build.sh 0.2.1 path/to/diskah output/diskah-mac.dmg
#
# The app is not signed by a developer known to Apple, which costs money every
# year. The signature it gets only says that nothing is missing or damaged,
# without which Macs with Apple chips refuse to start a program at all.
set -euo pipefail

version=$1
program=$2
output=$3
here=$(cd "$(dirname "$0")" && pwd)
root=$here/../..
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

app=$work/image/diskah.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$program" "$app/Contents/MacOS/diskah"
chmod 755 "$app/Contents/MacOS/diskah"
sed "s/VERSION/$version/" "$here/Info.plist" > "$app/Contents/Info.plist"
plutil -lint -s "$app/Contents/Info.plist"
cp "$root/LICENSE" "$app/Contents/Resources/LICENSE"

icons=$work/diskah.iconset
mkdir "$icons"
for size in 16 32 128 256 512; do
  sips -z $size $size "$here/icon.png" --out "$icons/icon_${size}x${size}.png" > /dev/null
  double=$((size * 2))
  sips -z $double $double "$here/icon.png" --out "$icons/icon_${size}x${size}@2x.png" > /dev/null
done
iconutil --convert icns --output "$app/Contents/Resources/diskah.icns" "$icons"

codesign --force --sign - "$app"
codesign --verify --strict "$app"

# So that the app can be dragged there right away.
ln -s /Applications "$work/image/Applications"
mkdir -p "$(dirname "$output")"
for attempt in 1 2 3; do
  # It sometimes says "Resource busy" for no good reason.
  hdiutil create -quiet -volname diskah -fs HFS+ -format ULFO -ov \
    -srcfolder "$work/image" "$output" && break
  [ $attempt = 3 ] && exit 1
  sleep 5
done
ls -l "$output"
