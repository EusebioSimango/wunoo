#!/bin/sh
# Builds the app for HarmonyOS into target/harmony/Wunoo-unsigned.hap. $1: the folder "native" of the SDK.
# HVIGOR_PATH: where "npm install @ohos/hvigor @ohos/hvigor-ohos-plugin" was done, and OHOS_BASE_SDK_HOME the SDK.
# A device only takes it once it is signed, for which Huawei wants an account.
set -eu
cd "$(dirname "$0")/.."
sdk=${1:?where the folder "native" of the SDK is}
target=aarch64-unknown-linux-ohos
clang="$sdk/llvm/bin/$target-clang"
[ -x "$clang" ] || { echo "There is no $clang" >&2; exit 1; }
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$clang"
export CC_aarch64_unknown_linux_ohos="$clang" CXX_aarch64_unknown_linux_ohos="$clang++" AR_aarch64_unknown_linux_ohos="$sdk/llvm/bin/llvm-ar"
export CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_ohos="$sdk/build/cmake/ohos.toolchain.cmake"
cargo build --locked --release -p wunoo-harmony --lib --target "$target"

# It puts what it makes beside what it is made of.
to=target/harmony/app
rm -rf target/harmony
mkdir -p "$to"
cp -R apps/harmony/. "$to/"
res="$to/entry/src/main/resources"
mkdir -p "$to/entry/libs/arm64-v8a" "$res/base/media" "$res/rawfile" "$to/AppScope/resources/base/media"
cp "target/$target/release/libwunoo_harmony.so" "$to/entry/libs/arm64-v8a/"
"$sdk/llvm/bin/llvm-strip" --strip-debug "$to/entry/libs/arm64-v8a/libwunoo_harmony.so"
# Pictures and letters are those of the other apps.
for i in $(grep -rhoE "app\.media\.[a-z0-9_]+" apps/harmony/entry/src/main/ets | sort -u | cut -d. -f3); do
    cp "crates/wunoo-desktop/ui/icons/$i.svg" "$res/base/media/"
done
cp assets/wunoo.svg "$res/base/media/icon.svg"
cp assets/wunoo.svg "$to/AppScope/resources/base/media/icon.svg"
cp assets/fonts/FamiljenGrotesk-Regular.ttf "$res/rawfile/FamiljenGrotesk.ttf"
cp assets/fonts/OFL.txt "$res/rawfile/"
cd "$to"
NODE_PATH="$HVIGOR_PATH/node_modules" node "$HVIGOR_PATH/node_modules/@ohos/hvigor/bin/hvigor.js" --no-daemon assembleHap -p product=default -p buildMode=release
cp entry/build/default/outputs/default/entry-default-unsigned.hap ../Wunoo-unsigned.hap
ls -l ../Wunoo-unsigned.hap
