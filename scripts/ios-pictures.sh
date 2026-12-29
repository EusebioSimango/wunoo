#!/bin/bash
# Pictures of all pages of the app for iPhones and iPads, with devices that are not there, in the simulator.
#     scripts/ios-pictures.sh DIR        after scripts/ios-app.sh try
set -euo pipefail
cd "$(dirname "$0")/.."
dir=$1; mkdir -p "$dir"
app=target/ios/Wunoo.app
runtime=$(scripts/ios-runtime.sh)
one() {
    local what=$1 kind=$2 id words page
    shift 2
    id=$(xcrun simctl create "wunoo $what" "$kind" "$runtime") || { echo "no $kind here"; return 0; }
    time xcrun simctl bootstatus "$id" -b > /dev/null
    xcrun simctl status_bar "$id" override --time 9:41 --batteryState charged --batteryLevel 100 --wifiBars 3 || true
    xcrun simctl install "$id" $app
    # It has a lot to do at first.
    sleep 10
    shot() {
        local name=$1; shift
        xcrun simctl terminate "$id" app.wunoo 2> /dev/null || true
        env SIMCTL_CHILD_WUNOO_PRETEND=1 "$@" xcrun simctl launch "$id" app.wunoo "${words[@]}" > /dev/null
        sleep 4
        xcrun simctl io "$id" screenshot "$dir/$what-$name.png" 2> /dev/null
        echo "$what $name"
    }
    for page in "$@"; do
        words=(-AppleLanguages '(en)')
        case $page in
            first) shot first SIMCTL_CHILD_WUNOO_PRETEND=first ;;
            chat) shot chat SIMCTL_CHILD_WUNOO_PAGE=messages SIMCTL_CHILD_WUNOO_CHAT=1 ;;
            dark-*)
                xcrun simctl ui "$id" appearance dark
                shot "$page" SIMCTL_CHILD_WUNOO_PAGE="${page#dark-}"
                xcrun simctl ui "$id" appearance light ;;
            large-*)
                words=(-AppleLanguages '(fr)')
                xcrun simctl ui "$id" content_size accessibility-extra-large
                shot "$page" SIMCTL_CHILD_WUNOO_PAGE="${page#large-}"
                xcrun simctl ui "$id" content_size large ;;
            fr-*)
                words=(-AppleLanguages '(fr)')
                shot "$page" SIMCTL_CHILD_WUNOO_PAGE="${page#fr-}" ;;
            *) shot "$page" SIMCTL_CHILD_WUNOO_PAGE="$page" ;;
        esac
    done
    xcrun simctl shutdown "$id"
}
one phone "iPhone 16 Pro" now dark-now first messages chat touchpad files settings fr-now
one small "iPhone SE (3rd generation)" now fr-files large-now large-files
one tablet "iPad Air 11-inch (M2)" now chat dark-files settings
