#!/bin/sh
# Packs target/release/wunoo as target/wunoo-<version>-1.<arch>.rpm for Fedora, openSUSE and others that
# take such packages. What it needs is said by the names of the libraries, which are the same everywhere,
# and not by those of packages, which are not.
set -eu
cd "$(dirname "$0")/.."
[ "${1-}" = --no-build ] || cargo build --release -p wunoo-desktop
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
top=$(mktemp -d)
trap 'rm -rf "$top"' EXIT
scripts/linux-tree.sh "$top/tree"

# These are only looked for once a window opens, so nothing in the program names them.
window=$(for l in libX11.so.6 libX11-xcb.so.1 libXcursor.so.1 libXi.so.6 libxkbcommon.so.0 libxkbcommon-x11.so.0 libwayland-client.so.0 libEGL.so.1 libGL.so.1; do
    echo "Requires: $l()(64bit)"
done)
# Folders that others have as well are not this package's own.
files=$(cd "$top/tree" && find . \( -type f -o -type l \) | sed -e 's|^\.||' -e 's|^/etc/|%config(noreplace) /etc/|')

cat > "$top/wunoo.spec" <<EOF
Name: wunoo
Version: $version
Release: 1
Summary: Your phones and computers, working as one
License: GPL-3.0-only AND OFL-1.1
URL: https://github.com/Tnsor-Labs/wunoo
Vendor: Tnsor Labs, Lda
$window
Requires: font(:lang=en)
Recommends: pipewire
Recommends: bluez
Recommends: fuse3
Recommends: polkit
Recommends: NetworkManager

%global debug_package %{nil}
%global __os_install_post %{nil}

%description
Continue videos and music on another device, send files, answer messages and
calls, and share the clipboard, directly over your own network.

%install
mkdir -p %{buildroot}
cp -a $top/tree/. %{buildroot}/

%files
%dir /usr/lib/wunoo
$files
EOF
rpmbuild -bb --quiet --define "_topdir $top/work" --define "_rpmdir $top/out" "$top/wunoo.spec"
for f in "$top"/out/*/*.rpm; do
    cp "$f" target/
    echo "target/$(basename "$f")"
done
