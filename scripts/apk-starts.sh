#!/bin/sh
# Installs an APK on the emulator that runs, starts it, and sees whether it is still there.
set -eu
adb install -r "$1"
adb logcat -c
adb shell am start -W -n app.wunoo/.MainActivity
sleep 15
if ! adb shell pidof app.wunoo; then
    adb logcat -d -b crash
    echo "It started and is gone." >&2
    exit 1
fi
