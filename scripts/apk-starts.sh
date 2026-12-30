#!/bin/sh
# Installs an APK on the emulator that runs, starts it, and sees whether it is still there, and how
# long it takes to begin when nothing of it is in memory.
set -eu
MOST=3000
adb install -r "$1"
adb logcat -c
adb shell am start -W -n app.wunoo/.MainActivity
sleep 15
if ! adb shell pidof app.wunoo; then
    adb logcat -d -b crash
    echo "It started and is gone." >&2
    exit 1
fi

took=
for _ in 1 2 3 4 5; do
    one=$(adb shell am start -W -S -n app.wunoo/.MainActivity | tr -d '\r' | sed -n 's/^TotalTime: //p')
    [ -n "$one" ] || { echo "It did not say how long it took to start." >&2; exit 1; }
    took="$took $one"
    sleep 3
done
# The one in the middle: a machine that others use, too, is slow now and then.
middle=$(printf '%s\n' $took | sort -n | sed -n 3p)
echo "From nothing it was there after$took ms, $middle in the middle."
if adb logcat -d | grep "ANR in app.wunoo"; then
    echo "It did not answer for a while." >&2
    exit 1
fi
if [ "$middle" -gt "$MOST" ]; then
    echo "That is more than $MOST ms." >&2
    exit 1
fi
