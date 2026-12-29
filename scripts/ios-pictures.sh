#!/bin/bash
# Pictures of all pages of the app for iPhones and iPads, with devices that are not there, in the simulator.
#     scripts/ios-pictures.sh DIR        after scripts/ios-app.sh try
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$1; mkdir -p "$dir"
app=target/ios/Wunoo.app
xcrun simctl list -j devicetypes runtimes > "$dir/simulators.json"
runtime=$(python3 -c "import json;print([r['identifier'] for r in json.load(open('$dir/simulators.json'))['runtimes'] if r['isAvailable'] and r['platform']=='iOS'][-1])")
one() {
    local what=$1 kind=$2 id
    id=$(xcrun simctl create "wunoo $what" "$kind" "$runtime") || { echo "no $kind here"; return 0; }
    xcrun simctl bootstatus "$id" -b > /dev/null
    xcrun simctl status_bar "$id" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3 || true
    xcrun simctl install "$id" $app
    shot() {
        local name=$1; shift
        xcrun simctl terminate "$id" app.wunoo 2> /dev/null || true
        env SIMCTL_CHILD_WUNOO_PRETEND=1 "$@" xcrun simctl launch "$id" app.wunoo "${words[@]}" > /dev/null
        sleep 4
        xcrun simctl io "$id" screenshot "$dir/$what-$name.png" 2> /dev/null
        echo "$what $name"
    }
    words=(-AppleLanguages '(en)')
    shot first SIMCTL_CHILD_WUNOO_PRETEND=first
    for page in now messages touchpad files settings; do shot $page SIMCTL_CHILD_WUNOO_PAGE=$page; done
    shot chat SIMCTL_CHILD_WUNOO_PAGE=messages SIMCTL_CHILD_WUNOO_CHAT=1
    xcrun simctl ui "$id" appearance dark
    shot now-dark SIMCTL_CHILD_WUNOO_PAGE=now
    xcrun simctl ui "$id" appearance light
    words=(-AppleLanguages '(fr)')
    shot fr-now SIMCTL_CHILD_WUNOO_PAGE=now
    xcrun simctl ui "$id" content_size accessibility-extra-large
    shot large-now SIMCTL_CHILD_WUNOO_PAGE=now
    shot large-files SIMCTL_CHILD_WUNOO_PAGE=files
    xcrun simctl shutdown "$id"
}
one phone "iPhone 16 Pro"
one small "iPhone SE (3rd generation)"
one tablet "iPad Air 11-inch (M2)"
rm "$dir/simulators.json"
