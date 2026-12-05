#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE_DIR="${REPO_ROOT}/subverse_core"
ANDROID_APP_DIR="${REPO_ROOT}/android/app"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-/home/v/Android/Sdk/ndk/28.0.12433566}"
export TOOLCHAIN="${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64"
export API_LEVEL=35

export AR_aarch64_linux_android="${TOOLCHAIN}/bin/llvm-ar"
export CC_aarch64_linux_android="${TOOLCHAIN}/bin/aarch64-linux-android${API_LEVEL}-clang"
export CXX_aarch64_linux_android="${TOOLCHAIN}/bin/aarch64-linux-android${API_LEVEL}-clang++"

export AR_x86_64_linux_android="${TOOLCHAIN}/bin/llvm-ar"
export CC_x86_64_linux_android="${TOOLCHAIN}/bin/x86_64-linux-android${API_LEVEL}-clang"
export CXX_x86_64_linux_android="${TOOLCHAIN}/bin/x86_64-linux-android${API_LEVEL}-clang++"

export PATH="${TOOLCHAIN}/bin:${PATH}"

echo "==> [1/5] Building host libsubverse_core.so & generating Kotlin UniFFI bindings..."
cd "${CORE_DIR}"
cargo build --lib
cargo run --features bindgen-cli --bin uniffi-bindgen -- generate \
  --library "${CORE_DIR}/target/debug/libsubverse_core.so" \
  --crate subverse_core \
  --metadata-no-deps \
  --language kotlin \
  --config "${CORE_DIR}/uniffi.toml" \
  --out-dir "${ANDROID_APP_DIR}/src/main/java" \
  --no-format

echo "==> [2/5] Cross-compiling libsubverse_core.so for Android (arm64-v8a & x86_64)..."
cargo build --release --lib --target aarch64-linux-android
cargo build --release --lib --target x86_64-linux-android

echo "==> [3/5] Copying Android native libraries to jniLibs..."
mkdir -p "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a"
mkdir -p "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64"
rm -f "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a/"*.so \
      "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64/"*.so
cp "${CORE_DIR}/target/aarch64-linux-android/release/libsubverse_core.so" \
   "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a/libsubverse_core.so"
cp "${CORE_DIR}/target/x86_64-linux-android/release/libsubverse_core.so" \
   "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64/libsubverse_core.so"

echo "==> [4/5] Syncing kcats stdlib blob cache into Android assets..."
CACHE_SRC="${HOME}/.local/share/kcats/cache"
ASSETS_CACHE_DIR="${ANDROID_APP_DIR}/src/main/assets/cache"
rm -rf "${ASSETS_CACHE_DIR}"
mkdir -p "${ASSETS_CACHE_DIR}"
find "${CACHE_SRC}" -maxdepth 1 \( -type f -o -type l \) ! -name '.*' -exec cp -aL {} "${ASSETS_CACHE_DIR}/" \;
(cd "${ASSETS_CACHE_DIR}" && LC_ALL=C find . -maxdepth 1 -type f | LC_ALL=C sort | xargs sha256sum | sha256sum | awk '{print $1}') \
  > "${ANDROID_APP_DIR}/src/main/assets/cache_stamp.txt"

echo "==> [5/5] Syncing core graph_node JSON schemas into Android assets..."
SCHEMAS_SRC="${SCHEMAS_SRC:-/home/jweiss/workspace/graph_node/schemas}"
ASSETS_SCHEMAS_DIR="${ANDROID_APP_DIR}/src/main/assets/schemas"
rm -rf "${ASSETS_SCHEMAS_DIR}"
mkdir -p "${ASSETS_SCHEMAS_DIR}"
cp -f "${SCHEMAS_SRC}"/*.json "${ASSETS_SCHEMAS_DIR}/"

echo "==> Done! Kotlin bindings, native libs, stdlib cache, and schemas synced to ${ANDROID_APP_DIR}."
