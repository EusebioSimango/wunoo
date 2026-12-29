#!/bin/sh
# Packs target/release/wunoo as target/wunoo_<version>_<arch>.deb for Debian, Ubuntu and Mint.
# It needs at least the C library of the machine it is built on, so build on the oldest one.
set -eu
cd "$(dirname "$0")/.."
[ "${1-}" = --no-build ] || cargo build --release -p wunoo-desktop
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
arch=$(dpkg --print-architecture)
root=$(mktemp -d)
trap 'rm -rf "$root"' EXIT
install -Dm755 target/release/wunoo "$root/deb/usr/bin/wunoo"
# Root starts it from there, so it is where only root can change it.
install -Dm755 target/release/wunoo-display "$root/deb/usr/lib/wunoo/wunoo-display"
target/release/wunoo package "$root/deb" > /dev/null
mkdir -p "$root/deb/usr/share/doc/wunoo"
cat > "$root/deb/usr/share/doc/wunoo/copyright" <<EOF
Wunoo, https://github.com/Tnsor-Labs/wunoo
Copyright (C) 2026 Tnsor Labs, Lda

This is free software under the GNU General Public License, version 3, without any warranty.
The licence is in /usr/share/common-licenses/GPL-3.

The font Familjen Grotesk in it is under the SIL Open Font Licence:

$(cat assets/fonts/OFL.txt)
EOF

# dpkg-shlibdeps wants a source package around it.
mkdir "$root/debian" && touch "$root/debian/control"
needs=$(cd "$root" && dpkg-shlibdeps -O deb/usr/bin/wunoo 2>/dev/null | sed 's/^shlibs:Depends=//')

# These are only looked for once a window opens, so nothing in the program names them.
window="libx11-6, libx11-xcb1, libxcursor1, libxi6, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libegl1, libgl1"

mkdir "$root/deb/DEBIAN"
cat > "$root/deb/DEBIAN/control" <<EOF
Package: wunoo
Version: $version
Architecture: $arch
Maintainer: Tnsor Labs, Lda
Section: net
Priority: optional
Installed-Size: $(du -sk "$root/deb" | cut -f1)
Depends: $needs, $window
Recommends: pipewire, libspa-0.2-bluetooth, bluez, fuse3, pkexec | policykit-1, network-manager
Suggests: v4l2loopback-dkms
Homepage: https://github.com/Tnsor-Labs/wunoo
Description: Your phones and computers, working as one
 Continue videos and music on another device, send files, answer messages and
 calls, and share the clipboard, directly over your own network.
EOF
(cd "$root/deb" && find etc -type f | sed 's|^|/|') > "$root/deb/DEBIAN/conffiles"
chmod -R u=rwX,go=rX "$root/deb"
out="target/wunoo_${version}_$arch.deb"
dpkg-deb --root-owner-group --build "$root/deb" "$out"
