#!/bin/bash
# Starts an old version, updates it the way the app does, and takes pictures.
#
#   installer/linux/test.sh output/diskah-linux-x86_64.AppImage pictures
#
# The release workflow runs this on a fresh computer, with a screen that only
# exists in memory. Do not run it on your own: it ends every diskah.
set -euo pipefail

new=$(readlink -f "$1")
mkdir -p "$2"
pictures=$(readlink -f "$2")
# A space, since people have those in their folders.
folder="$(mktemp -d)/my apps"
app=$folder/diskah.AppImage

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
  import -window root "$pictures/failed.png" || true
  ps aux | grep -i diskah || true
  exit 1
}

confirm() {
  local what=$1
  shift
  "$@" || { echo "Not so: $what"; exit 1; }
  echo "OK: $what"
}

windows() { xdotool search --onlyvisible --name '^diskah$' 2>/dev/null || true; }
is_open() { [ "$(windows | wc -l)" = 1 ]; }
is_gone() { ! kill -0 "$1" 2>/dev/null; }
mounts() { grep -c '/\.mount_diskah' /proc/self/mounts || true; }
is_mounted_once() { [ "$(mounts)" = 1 ]; }
is_not_mounted() { [ "$(mounts)" = 0 ]; }
is_new() { cmp -s "$app" "$new"; }
is_alone() { [ "$(find "$folder" -mindepth 1 | wc -l)" = 1 ]; }

mkdir -p "$folder"
# Anything after the end is ignored, so this one works, but differs.
(cat "$new"; echo old) > "$app"
chmod 755 "$app"

echo 'Starting the old version'
"$app" > "$pictures/old.log" 2>&1 &
old=$!
wait_until 'the window opens' is_open
sleep 5
import -window root "$pictures/linux.png"

echo 'Updating it while it is open'
# Not with `cargo test`, which would wait for the new version to end.
tests=$(cargo test --workspace --locked --no-run --message-format json |
  jq -r 'select(.executable and .target.name == "diskah") | .executable')
DISKAH_SETUP=$new APPIMAGE=$app APPDIR=$(dirname "$tests") \
  "$tests" run_the_installer_like_an_update --ignored > "$pictures/update.log" 2>&1 ||
  { cat "$pictures/update.log"; exit 1; }
confirm 'the file is the new version' is_new
kill "$old"
wait_until 'the old version has closed' is_gone "$old"
wait_until 'the new version opens' is_open
wait_until 'only the new version is mounted' is_mounted_once
confirm 'nothing is left behind' is_alone

echo 'Using it'
window=$(windows)
xdotool mousemove --window "$window" 600 170 click 1
sleep 3
import -window root "$pictures/linux-drive.png"
kill "$(xdotool getwindowpid "$window")"
wait_until 'nothing is mounted any more' is_not_mounted

echo 'Starting without the means to mount'
"$app" --appimage-extract-and-run /usr/lib > "$pictures/extracted.log" 2>&1 &
wait_until 'the window opens' is_open
sleep 10
import -window root "$pictures/linux-results.png"
kill "$(xdotool getwindowpid "$(windows)")"
