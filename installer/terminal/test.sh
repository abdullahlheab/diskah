#!/bin/bash
# Unpacks a download of the terminal version and tries it on a few files.
#
#   installer/terminal/test.sh output/diskah-cli-linux-x86_64.tar.gz
set -euo pipefail

download=$1
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir "$work/unpacked"
case $download in
  # The one that comes with Windows also opens these.
  *.zip) "$(cygpath --sysdir)/tar.exe" -xf "$download" -C "$work/unpacked" ;;
  *) tar -xzf "$download" -C "$work/unpacked" ;;
esac
export program=$work/unpacked/diskah-cli folder=$work/files

mkdir -p "$folder/videos"
head -c 3000000 /dev/urandom > "$folder/videos/cat.mp4"
cat "$folder/videos/cat.mp4" > "$folder/copy.mp4"
head -c 500000 /dev/urandom > "$folder/notes.txt"
# A Mac only knows how much space files take once they are written.
sync

expect() {
  local text=$1 output
  shift
  output=$("$@") || { echo "Failed: $*"; exit 1; }
  if ! grep -qF -- "$text" <<< "$output"; then
    printf 'Not in the answer to %s: %s\n%s\n' "$*" "$text" "$output"
    exit 1
  fi
  echo "OK: $text"
}

browse() {
  # Gives it time to scan, and then presses Q.
  local size='stty cols 120 rows 30'
  case $(uname) in
    Darwin) (sleep 3; printf q) | script -q /dev/null sh -c "$size; \"\$program\" \"\$folder\"" ;;
    *) (sleep 3; printf q) | script -qec "$size; \"\$program\" \"\$folder\"" /dev/null ;;
  esac
}

expect 'diskah-cli ' "$program" --version
expect 'notes.txt' "$program" "$folder"
expect 'cat.mp4' "$program" --largest "$folder"
expect 'copy.mp4' "$program" --duplicates "$folder"
# Windows has nothing that stands in for a terminal.
if command -v script > /dev/null; then
  # One word, since it skips spaces that are there already.
  expect 'Contents' browse
fi
