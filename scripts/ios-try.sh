#!/bin/bash
# The app for iPhones in the simulator, with a friend that is really there: they pair, and what the friend
# sends has to arrive. Pictures of it go to DIR.
#     scripts/ios-try.sh DIR        after scripts/ios-app.sh try
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$1; mkdir -p "$dir"
cargo build --locked -p wunoo-core --example friend
runtime=$(xcrun simctl list -j runtimes | python3 -c "import json,sys;print([r['identifier'] for r in json.load(sys.stdin)['runtimes'] if r['isAvailable'] and r['platform']=='iOS'][-1])")
id=$(xcrun simctl create "wunoo try" "iPhone 16 Pro" "$runtime")
xcrun simctl bootstatus "$id" -b > /dev/null
xcrun simctl install "$id" target/ios/Wunoo.app
home=$(mktemp -d)
FRIEND_IS_SEEN=1 target/debug/examples/friend "$home" wait wait file look music link wait wait ring wait wait quiet text wait wait > "$dir/friend.log" 2>&1 &
friend=$!
trap 'kill $friend 2>/dev/null || true; cat "$dir/friend.log"; xcrun simctl shutdown "$id" || true' EXIT
until grep -q "^wunoo:" "$dir/friend.log"; do sleep 0.2; done
SIMCTL_CHILD_WUNOO_LINK=$(grep "^wunoo:" "$dir/friend.log") SIMCTL_CHILD_WUNOO_LOG=1 \
    xcrun simctl launch --stdout="$PWD/$dir/app.log" --stderr="$PWD/$dir/app-errors.log" "$id" app.wunoo -AppleLanguages '(en)'
until_() { for _ in $(seq 300); do grep -q "$1" "$dir/friend.log" && return; kill -0 $friend 2>/dev/null || return 1; sleep 0.2; done; return 1; }
shot() { xcrun simctl io "$id" screenshot "$dir/try-$1.png" 2> /dev/null; }
until_ "^ok: connected" || { shot failed; exit 1; }
sleep 2; shot paired
until_ "^done: link"; sleep 4; shot plays
until_ "^done: ring"; sleep 4; shot rings
until_ "^done: text"; sleep 2; shot after
wait $friend
file=$(find "$(xcrun simctl get_app_container "$id" app.wunoo data)/Documents" -name '*.bin')
cmp "$file" "$home/a file, with ä and 👍.bin"
echo "ok: the file is the same"
