#!/usr/bin/env bash
# Usage: make-dmg.sh <release-binary> <outdir>
# Builds WangunGIS.app (ad-hoc signed) and a compressed .dmg. No Finder/AppleScript.
set -euo pipefail

bin=${1:?usage: make-dmg.sh <binary> <outdir>}
outdir=${2:?usage: make-dmg.sh <binary> <outdir>}
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

# Product version from the root Cargo.toml [workspace.package].
version=$(awk '/^\[workspace.package\]/{f=1;next} /^\[/{f=0} f&&/^version[ ]*=/{gsub(/["\r]/,"",$3);print $3;exit}' "$root/Cargo.toml")
[ -n "$version" ] || { echo "cannot read version from Cargo.toml" >&2; exit 1; }

mkdir -p "$outdir"
outdir=$(cd "$outdir" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT

stage="$work/stage"
app="$stage/WangunGIS.app"
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources"
cp "$bin" "$app/Contents/MacOS/wangungis"
chmod 755 "$app/Contents/MacOS/wangungis"
cp "$root/ui/assets/icon.icns" "$app/Contents/Resources/icon.icns"
cp "$root/LICENSE" "$root"/ui/fonts/OFL-*.txt "$app/Contents/Resources/"
sed "s/@VERSION@/$version/g" "$here/Info.plist.in" > "$app/Contents/Info.plist"
plutil -lint "$app/Contents/Info.plist"

# Copied files may carry xattrs that make codesign fail.
xattr -cr "$app"
# Ad-hoc signature: no paid identity, but arm64 macOS refuses unsigned code.
(cd "$stage" && codesign --force --deep --sign - WangunGIS.app)
codesign --verify --strict --verbose=2 "$app"

ln -s /Applications "$stage/Applications"

dmg="$outdir/WangunGIS-$version-macos-arm64.dmg"
hdiutil create -volname WangunGIS -srcfolder "$stage" -ov -format UDZO "$dmg"
hdiutil verify "$dmg"
echo "$dmg"
