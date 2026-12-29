#!/usr/bin/env bash
# run in a clean Ubuntu 24.04, the oldest system with a new enough ffmpeg.
# an AppImage built on a newer one won't start there
set -euo pipefail

app=$(cd "$(dirname "$0")/../app/src-tauri" && pwd)
cd "$app"
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
target=${CARGO_TARGET_DIR:-$app/target}
bundle=$target/release/bundle
appdir=$bundle/appimage/Preflight.AppDir
licences=$target/licences
doc=usr/share/doc/preflight

rm -rf "$licences" "$bundle"
mkdir -p "$licences"
cp ../../LICENSE "$licences/copyright"
cp ../ui/fonts/OFL.txt "$licences/fonts-OFL.txt"
cargo about generate --locked --fail about.hbs -o "$licences/rust-libraries.txt"

files=$(printf '"/%s/copyright": "%s/copyright", "/%s/fonts-OFL.txt": "%s/fonts-OFL.txt", "/%s/rust-libraries.txt": "%s/rust-libraries.txt"' \
  "$doc" "$licences" "$doc" "$licences" "$doc" "$licences")
# the AppImage's web view only plays sound with the plugins beside it
cargo tauri build --config \
  "{\"bundle\": {\"linux\": {\"deb\": {\"files\": {$files}}, \"appimage\": {\"bundleMediaFramework\": true, \"files\": {$files}}}}}" \
  -- --locked

# tauri puts in a sound plugin of its own, for a feature we don't use
find "$appdir" -name libgsttauriasset.so -delete
deb=$bundle/deb/Preflight_${version}_amd64.deb
rm -rf "$target/deb"
dpkg-deb -R "$deb" "$target/deb"
rm -r "$target/deb/usr/lib/Preflight"
sed -i '/usr\/lib\/Preflight\//d' "$target/deb/DEBIAN/md5sums"
dpkg-deb --root-owner-group -b "$target/deb" "$deb"
if dpkg-deb -c "$deb" | grep '\.so'; then
  echo "the .deb brings a library, and its licence isn't in there" >&2
  exit 1
fi

# the AppImage carries Ubuntu's own libraries, so it carries their licences too
libs=$appdir/$doc/system-libraries
mkdir -p "$libs"
find "$appdir" -type f -print0 | while IFS= read -r -d '' file; do
  [ "$(head -c 4 "$file" | tail -c 3)" = ELF ] || continue
  name=${file##*/}
  [ "$name" != preflight-app ] || continue
  # the AppImage tools' own launcher, listed below
  [ "$name" != AppRun.wrapped ] && [ "$name" != AppRun ] || continue
  owner=$(dpkg -S "*/$name" | sed -n 's/^\([^:,]*\).*/\1/p' | head -1)
  [ -n "$owner" ] || { echo "no licence found for $file" >&2; exit 1; }
  echo "$owner"
done | sort -u >"$target/system-packages"
test -s "$target/system-packages"

while read -r package; do
  cp -L "/usr/share/doc/$package/copyright" "$libs/$package.txt"
done <"$target/system-packages"
cp -rL /usr/share/common-licenses "$appdir/$doc/common-licenses"
{
  echo "This AppImage includes libraries from these Ubuntu 24.04 packages. They are"
  echo "separate files in usr/lib, so you can replace them. Their licences are in"
  echo "system-libraries, and the source of the exact version is at each address."
  echo
  xargs dpkg-query -W -f '${Package} ${Version}\n  https://launchpad.net/ubuntu/+source/${source:Package}/${source:Version}\n' <"$target/system-packages"
  echo
  echo "The part that opens the AppImage is from https://github.com/AppImage/type2-runtime"
  echo "(MIT), and its launcher from https://github.com/tauri-apps/binary-releases (MIT)."
  echo
  echo "FFmpeg is not included. Preflight uses the one installed on your computer."
} >"$appdir/$doc/system-libraries.txt"

if find "$appdir" -name 'ffmpeg*' -o -name 'libavcodec*' | grep -q .; then
  echo "ffmpeg is in the AppImage, and its licence isn't" >&2
  exit 1
fi

image=Preflight_${version}_amd64.AppImage
cd "$bundle/appimage"
rm -f "$image"
ARCH=x86_64 OUTPUT=$image LDAI_OUTPUT=$image \
  "$bundle/appimage/tools/linuxdeploy-plugin-appimage.AppImage" --appdir "$appdir"

mkdir "$bundle/dist"
cp "$image" "$deb" "$bundle/dist/"
cd "$bundle/dist"
sha256sum -- * >SHA256SUMS
cat SHA256SUMS
