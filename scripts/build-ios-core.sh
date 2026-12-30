#!/bin/sh
# Builds the core for iPhones and iPads, and all that Swift has to know of it, into target/ios. To be run
# before the app is built in Xcode, and whenever the core has changed. Only on a Mac.
#     scripts/build-ios-core.sh [iphoneos] [iphonesimulator] [--debug]
set -eu
cd "$(dirname "$0")/.."
export IPHONEOS_DEPLOYMENT_TARGET=16.0
for_=""; how=release
for a in "$@"; do case $a in --debug) how=debug ;; *) for_="$for_ $a" ;; esac; done
[ "$for_" ] || for_="iphoneos iphonesimulator"
flags="--locked -p wunoo-core --lib --features ffi"; [ $how = debug ] || flags="$flags --release"
out=target/ios
mkdir -p $out/swift $out/c
for sdk in $for_; do
    case $sdk in
        iphoneos) target=aarch64-apple-ios ;;
        *) if [ "$(uname -m)" = arm64 ]; then target=aarch64-apple-ios-sim; else target=x86_64-apple-ios; fi ;;
    esac
    rustup target add $target
    cargo rustc $flags --target $target --crate-type staticlib
    mkdir -p $out/$sdk
    cp target/$target/$how/libwunoo_core.a $out/$sdk/
done
# It reads what there is out of a library for this Mac.
env -u IPHONEOS_DEPLOYMENT_TARGET cargo build --locked -p wunoo-core --lib --bin uniffi-bindgen --features bindgen
made=$(mktemp -d)
target/debug/uniffi-bindgen generate --no-format --language swift --out-dir "$made" target/debug/libwunoo_core.dylib
cp "$made/wunooFFI.h" $out/c/
cp "$made/wunooFFI.modulemap" $out/c/module.modulemap
# Xcode builds everything anew that has a new date.
cmp -s "$made/wunoo.swift" $out/swift/wunoo.swift || cp "$made/wunoo.swift" $out/swift/
rm -r "$made"
