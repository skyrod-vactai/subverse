#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: sync_android.sh [OPTION]

Sync Rust core (libsubverse_core.so), Kotlin UniFFI bindings, kcats stdlib cache,
and graph_node JSON schemas into android/app.

Options:
  (default)             Build arm64-v8a only (physical ARM64 phones, e.g. Pixel 10 XL)
  -e, --emulator        Build both arm64-v8a and x86_64 (phone + emulator)
      --all-abis        Alias for --emulator
      --emulator-only   Build x86_64 only (Android emulator)
      --x86_64-only     Alias for --emulator-only
  -h, --help            Show this help message
EOF
}

BUILD_ARM64=1
BUILD_X86_64=0

while [ "$#" -gt 0 ]; do
  case "$1" in
    -e|--emulator|--all-abis)
      BUILD_ARM64=1
      BUILD_X86_64=1
      ;;
    --emulator-only|--x86_64-only)
      BUILD_ARM64=0
      BUILD_X86_64=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE_DIR="${REPO_ROOT}/subverse_core"
BINDGEN_DIR="${REPO_ROOT}/tools/uniffi_bindgen"
BINDGEN_BIN="${BINDGEN_DIR}/target/release/uniffi-bindgen"
ANDROID_APP_DIR="${REPO_ROOT}/android/app"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

export ANDROID_NDK_HOME="${ANDROID_NDK_HOME:-/home/v/Android/Sdk/ndk/28.0.12433566}"
export TOOLCHAIN="${ANDROID_NDK_HOME}/toolchains/llvm/prebuilt/linux-x86_64"
export API_LEVEL=35
export STRIP="${TOOLCHAIN}/bin/llvm-strip"

export AR_aarch64_linux_android="${TOOLCHAIN}/bin/llvm-ar"
export CC_aarch64_linux_android="${TOOLCHAIN}/bin/aarch64-linux-android${API_LEVEL}-clang"
export CXX_aarch64_linux_android="${TOOLCHAIN}/bin/aarch64-linux-android${API_LEVEL}-clang++"

export AR_x86_64_linux_android="${TOOLCHAIN}/bin/llvm-ar"
export CC_x86_64_linux_android="${TOOLCHAIN}/bin/x86_64-linux-android${API_LEVEL}-clang"
export CXX_x86_64_linux_android="${TOOLCHAIN}/bin/x86_64-linux-android${API_LEVEL}-clang++"

export PATH="${TOOLCHAIN}/bin:${PATH}"

TARGETS_DESC=()
if [ "${BUILD_ARM64}" -eq 1 ]; then
  TARGETS_DESC+=("arm64-v8a")
fi
if [ "${BUILD_X86_64}" -eq 1 ]; then
  TARGETS_DESC+=("x86_64")
fi

echo "==> [1/5] Cross-compiling libsubverse_core.so for Android (${TARGETS_DESC[*]})..."
cd "${CORE_DIR}"
if [ "${BUILD_ARM64}" -eq 1 ]; then
  cargo build --release --lib --target aarch64-linux-android
fi
if [ "${BUILD_X86_64}" -eq 1 ]; then
  cargo build --release --lib --target x86_64-linux-android
fi

if [ "${BUILD_ARM64}" -eq 1 ]; then
  BINDGEN_LIB="${CORE_DIR}/target/aarch64-linux-android/release/libsubverse_core.so"
else
  BINDGEN_LIB="${CORE_DIR}/target/x86_64-linux-android/release/libsubverse_core.so"
fi

echo "==> [2/5] Generating Kotlin UniFFI bindings..."
if [ ! -x "${BINDGEN_BIN}" ]; then
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml"
else
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml" --quiet
fi
"${BINDGEN_BIN}" generate \
  --library "${BINDGEN_LIB}" \
  --crate subverse_core \
  --metadata-no-deps \
  --language kotlin \
  --config "${CORE_DIR}/uniffi.toml" \
  --out-dir "${ANDROID_APP_DIR}/src/main/java" \
  --no-format

echo "==> [3/5] Installing & stripping Android native libraries in jniLibs..."
rm -rf "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a" \
       "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64"
if [ "${BUILD_ARM64}" -eq 1 ]; then
  mkdir -p "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a"
  cp "${CORE_DIR}/target/aarch64-linux-android/release/libsubverse_core.so" \
     "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a/libsubverse_core.so"
  "${STRIP}" --strip-unneeded "${ANDROID_APP_DIR}/src/main/jniLibs/arm64-v8a/libsubverse_core.so"
fi
if [ "${BUILD_X86_64}" -eq 1 ]; then
  mkdir -p "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64"
  cp "${CORE_DIR}/target/x86_64-linux-android/release/libsubverse_core.so" \
     "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64/libsubverse_core.so"
  "${STRIP}" --strip-unneeded "${ANDROID_APP_DIR}/src/main/jniLibs/x86_64/libsubverse_core.so"
fi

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

echo "==> Done! Kotlin bindings, native libs (${TARGETS_DESC[*]}), stdlib cache, and schemas synced to ${ANDROID_APP_DIR}."
