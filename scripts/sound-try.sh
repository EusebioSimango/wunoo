#!/usr/bin/env bash
# Tries what takes a sound system, in one of its own: without a phone, and without any sound on this
# computer. How a call goes on to another device (crates/wunoo-desktop/src/linux/relay.rs), and how
# several devices play the same thing (together.rs).
#   scripts/sound-try.sh TEST-PROGRAM [TEST...]
set -euo pipefail
test=$(realpath "$1") d=$(mktemp -d); shift
[ $# -gt 0 ] || set -- linux::relay::tests::a_call_goes_through linux::together::tests::all_are_heard_at_the_same_moment
mkdir -p "$d"/{run,state,config,wunoo}; chmod 700 "$d/run"
cp -r /usr/share/wireplumber "$d/wp"
# No devices of this computer: neither its sound cards, nor its cameras, nor Bluetooth.
rm -rf "$d/wp/bluetooth.lua.d"
sed -i '/bluetooth.lua/d' "$d/wp/wireplumber.conf"
sed -i -E 's/^(alsa|v4l2|libcamera)_monitor.enable\(\)/-- &/' "$d/wp/main.lua.d/90-enable-all.lua"
export XDG_RUNTIME_DIR=$d/run PIPEWIRE_RUNTIME_DIR=$d/run PULSE_SERVER=unix:$d/run/pulse/native \
  WUNOO_HOME=$d/wunoo XDG_STATE_HOME=$d/state XDG_CONFIG_HOME=$d/config WIREPLUMBER_CONFIG_DIR=$d/wp WIREPLUMBER_DATA_DIR=$d/wp
unset PIPEWIRE_REMOTE
dbus-run-session -- bash -c '
  pipewire & a=$!; sleep .5; wireplumber & b=$!; pipewire-pulse & c=$!; sleep 1.5
  trap "kill $c $b $a" EXIT
  for s in speaker:1000 other:900; do
    pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=${s%:*} priority.session=${s#*:} media.class=Audio/Sink object.linger=true audio.position=[FL FR] }" > /dev/null
    sleep .5
  done
  "$0" --ignored --nocapture --test-threads=1 --exact "$@"' "$test" "$@" && r=0 || r=$?
# The desktop may have put its own there.
fusermount -u "$d/run/gvfs" 2> /dev/null || true
rm -rf "$d"
exit $r
