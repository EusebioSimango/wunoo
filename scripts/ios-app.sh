#!/bin/sh
# Builds the app for iPhones and iPads. Only on a Mac with Xcode 16 or newer.
#     scripts/ios-app.sh try    for the simulator: target/ios/Wunoo.app
#     scripts/ios-app.sh        for real ones: target/ios/Wunoo.ipa, which nobody has signed yet. That is
#                               done with the account of whoever puts it on their own device
set -eu
cd "$(dirname "$0")/.."
if [ "${1-}" = try ]; then sdk=iphonesimulator how=Debug core=--debug; else sdk=iphoneos how=Release core=; fi
scripts/build-ios-core.sh $sdk $core
# Swift is told once what it does not have to do, and not at every line.
xcodebuild -project apps/ios/Wunoo.xcodeproj -scheme Wunoo -configuration $how -sdk $sdk -derivedDataPath target/ios/xcode \
    -destination "generic/platform=$([ $sdk = iphoneos ] && echo iOS || echo iOS Simulator)" \
    ARCHS="$([ $sdk = iphoneos ] && echo arm64 || uname -m)" CODE_SIGNING_ALLOWED=NO -quiet build
app=target/ios/xcode/Build/Products/$how-$sdk/Wunoo.app
if [ $sdk = iphonesimulator ]; then
    rm -rf target/ios/Wunoo.app
    cp -R "$app" target/ios/
else
    in=$(mktemp -d)
    mkdir "$in/Payload"
    cp -R "$app" "$in/Payload/"
    rm -f target/ios/Wunoo.ipa
    (cd "$in" && zip -qry - Payload) > target/ios/Wunoo.ipa
    rm -r "$in"
    ls -l target/ios/Wunoo.ipa
fi
