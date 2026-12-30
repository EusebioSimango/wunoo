#!/bin/bash
# Tries how a Mac is heard together with other devices (crates/wunoo-desktop/src/mac/together.rs), on
# GitHub's Macs only: it changes who may hear the sound of others, and what this Mac plays on. That is a
# loudspeaker which hands over what it was given.
set -euo pipefail
[ -n "${GITHUB_ACTIONS-}" ] || { echo "not on a Mac that somebody uses"; exit 1; }
cd "$(dirname "$0")/.."
brew install blackhole-2ch switchaudio-osx > /dev/null
sudo killall coreaudiod
sleep 4
SwitchAudioSource -t output -s "BlackHole 2ch"
# Whoever may use the microphone or see the screen here may hear others as well.
for of in "$HOME" ""; do
    sudo sqlite3 "$of/Library/Application Support/com.apple.TCC/TCC.db" "
        create temp table t as select * from access where service in ('kTCCServiceMicrophone', 'kTCCServiceScreenCapture');
        update t set service = 'kTCCServiceAudioCapture', auth_value = 2;
        insert or replace into access select * from t;"
done
sudo killall tccd || true
sleep 2
cargo test --locked -p wunoo-desktop --bin wunoo -- --ignored --nocapture --exact mac::together::tests::this_mac_joins_in
