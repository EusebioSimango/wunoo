#!/usr/bin/env bash
# Tries how a call goes on to another device (crates/wunoo-desktop/src/linux/relay.rs), in a sound
# system of its own: without a phone, and without any sound on this computer.
#   scripts/call-relay-try.sh TEST-PROGRAM
set -euo pipefail
test=$(realpath "$1") d=$(mktemp -d)
mkdir -p "$d"/{run,state,config}; chmod 700 "$d/run"
cp -r /usr/share/wireplumber "$d/wp"
# No devices of this computer: neither its sound cards, nor its cameras, nor Bluetooth.
rm -rf "$d/wp/bluetooth.lua.d"
sed -i '/bluetooth.lua/d' "$d/wp/wireplumber.conf"
sed -i -E 's/^(alsa|v4l2|libcamera)_monitor.enable\(\)/-- &/' "$d/wp/main.lua.d/90-enable-all.lua"
export XDG_RUNTIME_DIR=$d/run PIPEWIRE_RUNTIME_DIR=$d/run PULSE_SERVER=unix:$d/run/pulse/native \
  XDG_STATE_HOME=$d/state XDG_CONFIG_HOME=$d/config WIREPLUMBER_CONFIG_DIR=$d/wp WIREPLUMBER_DATA_DIR=$d/wp
unset PIPEWIRE_REMOTE
dbus-run-session -- bash -c '
  pipewire & a=$!; sleep .5; wireplumber & b=$!; sleep 1.5
  trap "kill $b $a" EXIT
  pw-cli create-node adapter "{ factory.name=support.null-audio-sink node.name=speaker media.class=Audio/Sink object.linger=true audio.position=[FL FR] }" > /dev/null
  sleep .5
  "$0" --ignored --nocapture --exact linux::relay::tests::a_call_goes_through' "$test" && r=0 || r=$?
rm -rf "$d"
exit $r
