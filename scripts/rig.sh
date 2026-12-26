#!/usr/bin/env bash
# Measures on a real phone how it shows its screen, without its screen: `Rig.kt` draws a page that
# scrolls, and shows it with the code of the app. Nothing of the phone is seen, nobody there is
# asked, and the app on it is left alone.
#
#   scripts/rig.sh build                      puts it on the phone
#   scripts/rig.sh run [what=…] [seconds=…]   flings, slow, film or still. Pair with <phone>:47600,
#                                             from a device with the name "Desk a" (or peer=…)
#   scripts/rig.sh remove                     takes all of it away again
#
# PAGE is what it shows: raw RGBA, 1080 pixels wide. ADB_SERIAL says which phone.
set -euo pipefail
cd "$(dirname "$0")/.."

adb="${ANDROID_HOME:-$HOME/Android/Sdk}/platform-tools/adb${ADB_SERIAL:+ -s $ADB_SERIAL}"
there=/data/local/tmp/wunoo-rig
case ${1:-} in
  build)
    (cd apps/android && ./gradlew :app:assembleDebug -Pabi=arm64-v8a -Pcore=release -q --max-workers=4)
    here=$(mktemp -d); trap 'rm -r "$here"' EXIT
    apk=apps/android/app/build/outputs/apk/debug/app-debug.apk
    unzip -qj "$apk" 'lib/arm64-v8a/*' -d "$here"
    $adb shell mkdir -p $there/node $there/files
    $adb push "$apk" $there/app.apk
    $adb push "$here"/libjnidispatch.so "$here"/libwunoo_core.so $there/
    [ -z "${PAGE:-}" ] || $adb push "$PAGE" $there/page.raw
    ;;
  run)
    shift
    $adb shell "LD_LIBRARY_PATH=$there CLASSPATH=$there/app.apk exec app_process / app.wunoo.Rig home=$there $*"
    ;;
  remove) $adb shell rm -r $there ;;
  *) sed -n '2,/^set/p' "$0" | grep '^#' | cut -c3-; exit 1 ;;
esac
