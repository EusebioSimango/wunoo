#!/bin/sh
# Puts all that a package for Linux has into the folder $1, as it will be on the system. What is built
# has to be there already.
set -eu
cd "$(dirname "$0")/.."
to=$1
install -Dm755 target/release/wunoo "$to/usr/bin/wunoo"
# Root starts it from there, so it is where only root can change it.
install -Dm755 target/release/wunoo-display "$to/usr/lib/wunoo/wunoo-display"
# For phones that do not have it yet.
[ ! -f target/wunoo.apk ] || install -Dm644 target/wunoo.apk "$to/usr/share/wunoo/wunoo.apk"
target/release/wunoo package "$to" > /dev/null
mkdir -p "$to/usr/share/doc/wunoo"
cat > "$to/usr/share/doc/wunoo/copyright" <<EOF
Wunoo, https://github.com/Tnsor-Labs/wunoo
Copyright (C) 2026 Tnsor Labs, Lda

This is free software under the GNU General Public License, version 3, without any warranty.
The licence is at https://www.gnu.org/licenses/gpl-3.0.html, and on many systems in
/usr/share/common-licenses/GPL-3.

The font Familjen Grotesk in it is under the SIL Open Font Licence:

$(cat assets/fonts/OFL.txt)
EOF
chmod -R u=rwX,go=rX "$to"
