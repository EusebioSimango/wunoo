#!/usr/bin/env bash
# Builds the shared core for Android and generates its Kotlin bindings.
# Called by Gradle; can be run by hand.
#
#   scripts/build-android-core.sh [debug|release] [abi...]
set -euo pipefail
cd "$(dirname "$0")/.."

profile=${1:-debug}; shift || true
abis=("$@"); [ ${#abis[@]} -gt 0 ] || abis=(arm64-v8a x86_64)
sdk=${ANDROID_HOME:-${ANDROID_SDK_ROOT:-$HOME/Android/Sdk}}
ndk=${ANDROID_NDK_HOME:-$(ls -d "$sdk"/ndk/* 2>/dev/null | sort -V | tail -1)}
[ -d "$ndk" ] || { echo "Android NDK not found; set ANDROID_NDK_HOME" >&2; exit 1; }
host=$(ls "$ndk/toolchains/llvm/prebuilt" | head -1)
bin="$ndk/toolchains/llvm/prebuilt/$host/bin"
api=30
out=apps/android/app/build/generated/wunoo
dir=$profile; flags=(); [ "$profile" = release ] && flags=(--release)

# One from an earlier build would no longer fit to the rest.
for old in "$out"/jniLibs/*/; do
  old=$(basename "$old")
  [[ " ${abis[*]} " == *" $old "* ]] || rm -rf "${out:?}/jniLibs/$old"
done

for abi in "${abis[@]}"; do
  case $abi in
    arm64-v8a)   target=aarch64-linux-android ;;
    x86_64)      target=x86_64-linux-android ;;
    *) echo "unsupported ABI: $abi" >&2; exit 1 ;;
  esac
  rustup target list --installed | grep -qx "$target" || rustup target add "$target"
  env_target=${target//-/_}
  export "CARGO_TARGET_$(tr a-z A-Z <<<"$env_target")_LINKER=$bin/${target}${api}-clang"
  export "CC_$env_target=$bin/${target}${api}-clang" "CXX_$env_target=$bin/${target}${api}-clang++"
  export "AR_$env_target=$bin/llvm-ar"
  export ANDROID_NDK_ROOT="$ndk"
  # Android 15+ devices may use 16 KB pages.
  export "CARGO_TARGET_$(tr a-z A-Z <<<"$env_target")_RUSTFLAGS=-C link-arg=-Wl,-z,max-page-size=16384"
  cargo build -p wunoo-core --lib --features ffi --target "$target" ${flags[@]+"${flags[@]}"}
  mkdir -p "$out/jniLibs/$abi"
  cp "target/$target/$dir/libwunoo_core.so" "$out/jniLibs/$abi/"
  # Bindings come from the library's metadata, which release builds strip away.
  lib="target/$target/$dir/libwunoo_core.so"
done

cargo build -p wunoo-core --lib --features ffi
cargo run -q -p wunoo-core --features bindgen --bin uniffi-bindgen -- \
  generate --library target/debug/libwunoo_core.so --language kotlin --no-format --out-dir "$out/kotlin"
