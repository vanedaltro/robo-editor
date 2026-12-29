#!/bin/sh
# Packs the built programs as a .deb and as a plain archive.
#
#   packaging/linux/package.sh VERSION FOLDER_WITH_PROGRAMS OUTDIR
set -eu
version=$1 bin=$2 out=$3
here=$(cd "$(dirname "$0")" && pwd)
arch=$(dpkg --print-architecture)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

usr=$work/deb/usr
install -Dm755 "$bin/solder" "$usr/bin/solder"
install -Dm755 "$bin/solder-cli" "$usr/bin/solder-cli"
install -Dm644 "$here/solder.desktop" "$usr/share/applications/solder.desktop"
install -Dm644 "$here/../solder.png" "$usr/share/icons/hicolor/512x512/apps/solder.png"
install -Dm644 "$here/../../LICENSE" "$usr/share/doc/solder/copyright"
install -Dm644 "$here/../../THIRD-PARTY.md" "$usr/share/doc/solder/THIRD-PARTY.md"

# The package archive gives the names of the packages that the programs are linked to.
# The rest is opened while running, where only a person would notice that it is missing.
mkdir -p "$work/debian"
touch "$work/debian/control"
linked=$(cd "$work" && dpkg-shlibdeps -O deb/usr/bin/solder deb/usr/bin/solder-cli 2>/dev/null | sed -n 's/^shlibs:Depends=//p')
mkdir "$work/deb/DEBIAN"
cat > "$work/deb/DEBIAN/control" <<EOF
Package: solder-ide
Version: $version
Architecture: $arch
Maintainer: Solder <https://github.com/vanedaltro/robo-editor>
Homepage: https://vanedaltro.github.io/robo-editor/
Section: devel
Priority: optional
Depends: $linked, libvulkan1, libwayland-client0, libxkbcommon-x11-0
Recommends: mesa-vulkan-drivers, clang | g++
Suggests: clangd
Description: ESP32 and Arduino IDE that simulates your code and circuit together
 Write ESP32 or Arduino code, draw the circuit and run both together before you touch a
 wire. Then upload to the real board and look at its signals.
EOF
dpkg-deb --root-owner-group --build "$work/deb" "$out/solder-$version-linux-$arch.deb"

name=solder-$version-linux-$arch
mkdir "$work/$name"
cp "$bin/solder" "$bin/solder-cli" "$here/solder.desktop" "$here/../solder.png" "$here/../../LICENSE" "$here/../../THIRD-PARTY.md" "$work/$name"
tar -C "$work" -czf "$out/$name.tar.gz" "$name"
