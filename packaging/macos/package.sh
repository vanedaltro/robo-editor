#!/bin/sh
# Packs the built programs as Solder.app in a disk image, and the terminal app as an archive.
#
#   packaging/macos/package.sh VERSION OUTDIR FOLDER_WITH_PROGRAMS...
#
# With a folder for each kind of processor, the result runs on all of them. The app is
# signed without a certificate, so macOS asks before it opens a downloaded one.
set -eu
version=$1 out=$2
shift 2
here=$(cd "$(dirname "$0")" && pwd)
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
mkdir -p "$out"

join() {
    name=$1
    shift
    for dir; do set -- "$@" "$dir/$name"; shift; done
    lipo -create "$@" -output "$work/$name"
    codesign --force --sign - "$work/$name"
}
join solder "$@"
join solder-cli "$@"

app=$work/image/Solder.app/Contents
mkdir -p "$app/MacOS" "$app/Resources"
cp "$work/solder" "$work/solder-cli" "$app/MacOS"
cp "$here/../solder.icns" "$here/../../LICENSE" "$here/../../THIRD-PARTY.md" "$app/Resources"
sed "s/__VERSION__/$version/" "$here/Info.plist" > "$app/Info.plist"
codesign --force --sign - "$work/image/Solder.app"
codesign --verify --deep --strict "$work/image/Solder.app"
ln -s /Applications "$work/image/Applications"
# The Mac may still be looking through the new files, which makes the image busy.
try=1
until hdiutil create -volname Solder -srcfolder "$work/image" -format UDZO -ov "$out/solder-$version-macos.dmg"; do
    [ $try -lt 3 ] || { echo "The disk image could not be made." >&2; exit 1; }
    try=$((try + 1))
    sleep 10
done

mkdir "$work/solder-cli-$version"
cp "$work/solder-cli" "$here/../../LICENSE" "$here/../../THIRD-PARTY.md" "$work/solder-cli-$version"
tar -C "$work" -czf "$out/solder-cli-$version-macos.tar.gz" "solder-cli-$version"
