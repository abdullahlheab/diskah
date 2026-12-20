#!/bin/bash
# Makes the AppImage, a single file that runs on most Linux desktops.
#
#   installer/linux/build.sh target/release/diskah output/diskah-linux-x86_64.AppImage
#
# The program has to be for the kind of computer this runs on. Needs curl and
# mksquashfs. An AppImage is a small program, the runtime, with
# a compressed folder attached, which it shows the app as if it were a drive.
set -euo pipefail

program=$1
output=$2
here=$(dirname "$(readlink -f "$0")")
root=$here/../..
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

# To use a newer one, change all of this after looking at what is new in it.
kind=$(uname -m)
runtime=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-$kind
case $kind in
  x86_64) checksum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d ;;
  aarch64) checksum=00cbdfcf917cc6c0ff6d3347d59e0ca1f7f45a6df1a428a0d6d8a78664d87444 ;;
  *) echo "Not prepared for $kind"; exit 1 ;;
esac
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
