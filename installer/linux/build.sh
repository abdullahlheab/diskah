#!/bin/bash
# Makes the AppImage, a single file that runs on most Linux desktops.
#
#   installer/linux/build.sh target/release/diskah output/diskah-linux-x86_64.AppImage
#
# Needs curl and mksquashfs. An AppImage is a small program, the runtime, with
# a compressed folder attached, which it shows the app as if it were a drive.
set -euo pipefail

program=$1
output=$2
here=$(dirname "$(readlink -f "$0")")
root=$here/../..
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# To use a newer one, change all three after looking at what is new in it.
runtime=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
checksum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d
curl --fail --silent --show-error --location --retry 3 --output "$work/runtime" "$runtime"
echo "$checksum  $work/runtime" | sha256sum --check --quiet

app=$work/diskah.AppDir
install -D --mode=755 "$program" "$app/usr/bin/diskah"
install -D --mode=644 "$root/LICENSE" "$app/usr/share/licenses/diskah/LICENSE"
install --mode=644 "$here/diskah.desktop" "$app/diskah.desktop"
install --mode=644 "$root/crates/diskah/assets/icon.png" "$app/diskah.png"
ln -s diskah.png "$app/.DirIcon"
ln -s usr/bin/diskah "$app/AppRun"

mksquashfs "$app" "$work/content" -root-owned -noappend -quiet -no-progress \
  -comp zstd -Xcompression-level 19
mkdir -p "$(dirname "$output")"
cat "$work/runtime" "$work/content" > "$output"
chmod 755 "$output"
ls -l "$output"
