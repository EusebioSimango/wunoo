#!/bin/sh
# Makes target/Wunoo.app out of target/release/wunoo, and target/Wunoo-<version>-<arch>.dmg with it. As
# it is signed by nobody whom Apple knows, a Mac asks its user before it opens it the first time.
set -eu
cd "$(dirname "$0")/.."
[ "${1-}" = --no-build ] || cargo build --release -p wunoo-desktop --bin wunoo
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
rm -rf target/Wunoo.app
target/release/wunoo package target
mkdir -p target/Wunoo.app/Contents/MacOS target/Wunoo.app/Contents/Resources
install -m755 target/release/wunoo target/Wunoo.app/Contents/MacOS/wunoo
cp assets/fonts/OFL.txt target/Wunoo.app/Contents/Resources/
# For phones that do not have it yet.
[ ! -f target/wunoo.apk ] || cp target/wunoo.apk target/Wunoo.app/Contents/Resources/
plutil -lint target/Wunoo.app/Contents/Info.plist
codesign --force --sign - target/Wunoo.app
codesign --verify --strict target/Wunoo.app

in=$(mktemp -d)
trap 'rm -rf "$in"' EXIT
cp -R target/Wunoo.app "$in/"
ln -s /Applications "$in/Applications"
dmg="target/Wunoo-$version-$(uname -m).dmg"
rm -f "$dmg"
# The disk it makes is sometimes still in use for a moment.
for n in 1 2 3; do
    hdiutil create -quiet -volname Wunoo -srcfolder "$in" -format UDZO "$dmg" && break
    [ $n != 3 ] && sleep 5
done
ls -l "$dmg"
