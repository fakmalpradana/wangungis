#!/usr/bin/env bash
# Usage: make-deb.sh <release-binary> <outdir>
# wangungis-automodel is taken from the folder of <release-binary>.
# Builds wangungis_<version>_amd64.deb with dpkg-deb. Run on Debian/Ubuntu.
set -euo pipefail

bin=${1:?usage: make-deb.sh <binary> <outdir>}
outdir=${2:?usage: make-deb.sh <binary> <outdir>}
bin=$(cd "$(dirname "$bin")" && pwd)/$(basename "$bin")
tool=$(dirname "$bin")/wangungis-automodel
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)

version=$(awk '/^\[workspace.package\]/{f=1;next} /^\[/{f=0} f&&/^version[ ]*=/{gsub(/["\r]/,"",$3);print $3;exit}' "$root/Cargo.toml")
[ -n "$version" ] || { echo "cannot read version from Cargo.toml" >&2; exit 1; }
# Debian sorts "-rc" after the release; "~" sorts before it.
version=${version/-/\~}

mkdir -p "$outdir"
outdir=$(cd "$outdir" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
pkg="$work/pkg"

install -Dm755 "$bin" "$pkg/usr/bin/wangungis"
install -Dm755 "$tool" "$pkg/usr/bin/wangungis-automodel"
install -Dm644 "$here/wangungis.desktop" "$pkg/usr/share/applications/wangungis.desktop"
install -Dm644 "$root/ui/assets/icon-256.png" "$pkg/usr/share/icons/hicolor/256x256/apps/wangungis.png"
doc="$pkg/usr/share/doc/wangungis"
mkdir -p "$doc"
{
  echo "WangunGIS is licensed under AGPL-3.0-only. Full text:"
  echo
  cat "$root/LICENSE"
  for f in "$root"/ui/fonts/OFL-*.txt; do
    printf '\n\n----- %s -----\n\n' "$(basename "$f")"
    cat "$f"
  done
} > "$doc/copyright"
chmod 644 "$doc/copyright"

# Depends, part 1: linked libraries. Map each DT_NEEDED soname to its package
# (dpkg-shlibdeps needs a debian/ source tree; this gives the same answer here).
deps=""
for soname in $(for f in "$bin" "$tool"; do objdump -p "$f"; done | awk '/NEEDED/{print $2}' | sort -u); do
  path=$(PATH="$PATH:/sbin:/usr/sbin" ldconfig -p | awk -v s="$soname" '$1==s && /x86-64/{print $NF;exit}')
  [ -n "$path" ] || { echo "cannot resolve $soname" >&2; exit 1; }
  real=$(readlink -f "$path")
  # usr-merge: dpkg may still list the file under /lib; skip diversion lines.
  p=$( { dpkg -S "$real" 2>/dev/null || dpkg -S "${real#/usr}" 2>/dev/null || true; } | { grep -v '^diversion ' || true; } | head -n1 | cut -d: -f1)
  [ -n "$p" ] || { echo "no package owns $path" >&2; exit 1; }
  deps="$deps $p"
done
# libc6 gets a version floor from the build host's glibc (Ubuntu 24.04 runner).
glibc=$(dpkg-query -W -f='${Version}' libc6:amd64 | sed 's/-.*//')
depends="libc6 (>= $glibc)"
for p in $(printf '%s\n' "$deps" | tr ' ' '\n' | sort -u | grep -v -x libc6 || true); do
  depends="$depends, $p"
done
# Part 2: libraries winit and wgpu dlopen at runtime, invisible to objdump:
# Vulkan or GL for rendering; xkbcommon, Wayland and X11 for windowing and input.
depends="$depends, libvulkan1 | libgl1, libegl1, libwayland-egl1, libxkbcommon0, libwayland-client0, libx11-6, libxcursor1, libxi6, libxrandr2"

size=$(du -sk "$pkg" | cut -f1)
mkdir "$pkg/DEBIAN"
cat > "$pkg/DEBIAN/control" <<CTL
Package: wangungis
Version: $version
Architecture: amd64
Maintainer: WangunGIS contributors <noreply@github.com>
Installed-Size: $size
Depends: $depends
Section: graphics
Priority: optional
Homepage: https://github.com/fakmalpradana/wangungis
Description: 3D modeling for buildings and city models
 WangunGIS is a desktop 3D modeling application with a SketchUp-like
 workflow, aimed at fast, precise LOD1-LOD3 building models.
CTL

deb="$outdir/wangungis_${version}_amd64.deb"
dpkg-deb --root-owner-group --build "$pkg" "$deb"
dpkg-deb --info "$deb"
contents=$(dpkg-deb --contents "$deb")
echo "$contents"
for f in usr/bin/wangungis usr/bin/wangungis-automodel usr/share/applications/wangungis.desktop usr/share/icons/hicolor/256x256/apps/wangungis.png; do
  grep -q "\./$f\$" <<<"$contents" || { echo "missing $f in deb" >&2; exit 1; }
done
echo "$deb"
