#!/bin/sh
# Builds the shared core for HarmonyOS with the native part of its SDK, which is given.
set -eu
cd "$(dirname "$0")/.."
sdk=${1:?where the folder "native" of the SDK is}
target=aarch64-unknown-linux-ohos
clang="$sdk/llvm/bin/$target-clang"
[ -x "$clang" ] || { echo "There is no $clang" >&2; exit 1; }
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_OHOS_LINKER="$clang"
export CC_aarch64_unknown_linux_ohos="$clang" CXX_aarch64_unknown_linux_ohos="$clang++" AR_aarch64_unknown_linux_ohos="$sdk/llvm/bin/llvm-ar"
export CMAKE_TOOLCHAIN_FILE_aarch64_unknown_linux_ohos="$sdk/build/cmake/ohos.toolchain.cmake"
cargo build --locked -p wunoo-core --lib --target "$target"
