#!/bin/bash
# Installs an old version, updates it the way the app does, and takes pictures.
#
#   installer/mac/test.sh old/diskah-mac.dmg output/diskah-mac.dmg 0.2.1 pictures
#
# The release workflow runs this on a fresh computer. Do not run it on your own:
# it replaces and then removes the diskah installed there.
set -euo pipefail

old_image=$1
new_image=$(cd "$(dirname "$2")" && pwd)/$(basename "$2")
new_version=$3
mkdir -p "$4"
pictures=$(cd "$4" && pwd)
here=$(cd "$(dirname "$0")" && pwd)
app=/Applications/diskah.app
work=$(mktemp -d)
swiftc -o "$work/windows" "$here/windows.swift"

wait_until() {
  local what=$1
  shift
  for _ in $(seq 120); do
    if "$@"; then
      echo "OK: $what"
      return
    fi
    sleep 0.5
  done
  echo "Not within a minute: $what"
  screencapture -x "$pictures/failed.png" || true
  ps aux | grep -i diskah || true
  exit 1
}

confirm() {
  local what=$1
  shift
  "$@" || { echo "Not so: $what"; exit 1; }
  echo "OK: $what"
}

window() { "$work/windows" | sort -u; }
is_open() { [ -n "$(window)" ]; }
is_gone() { ! kill -0 "$1" 2>/dev/null; }
is_another() { [ -n "$(window)" ] && [ "$(window)" != "$1" ]; }
version() { /usr/libexec/PlistBuddy -c 'Print CFBundleShortVersionString' "$app/Contents/Info.plist"; }
is_new() { [ "$(version)" = "$new_version" ]; }
is_clean() { [ -z "$(find /Applications -maxdepth 1 -name '.diskah*')" ] && [ ! -e "$TMPDIR/diskah-update" ]; }

echo 'Installing the old version'
hdiutil attach -quiet -nobrowse -readonly -mountpoint "$work/image" "$old_image"
[ "$(readlink "$work/image/Applications")" = /Applications ]
ditto "$work/image/diskah.app" "$app"
hdiutil detach -quiet "$work/image"
codesign --verify --strict --verbose=2 "$app"
lipo -archs "$app/Contents/MacOS/diskah"
open "$app"
wait_until 'the window opens' is_open
old=$(window)
sleep 5
screencapture -x "$pictures/mac.png"

echo "Updating to $new_version while it is open"
# Not with `cargo test`, which would wait for the new version to end.
tests=$(cargo test --workspace --locked --no-run --message-format json |
  jq -r 'select(.executable and .target.name == "diskah") | .executable')
ln -s "$tests" "$app/Contents/MacOS/test"
DISKAH_SETUP=$new_image "$app/Contents/MacOS/test" run_the_installer_like_an_update --ignored
confirm 'the new version is in its place' is_new
codesign --verify --strict "$app"
kill "$old"
wait_until 'the old version has closed' is_gone "$old"
wait_until 'the new version opens' is_another "$old"
wait_until 'nothing is left behind' is_clean
sleep 5
screencapture -x "$pictures/mac-updated.png"
updated=$(window)
kill "$updated"
wait_until 'the new version has closed' is_gone "$updated"

echo 'Using it'
open "$app" --args /usr/share
wait_until 'the window opens' is_open
sleep 10
screencapture -x "$pictures/mac-results.png"
kill "$(window)"
rm -rf "$app"
