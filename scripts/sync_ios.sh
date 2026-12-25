#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: sync_ios.sh [OPTION...]

Sync Rust core (SubverseCore.xcframework), Swift UniFFI bindings, kcats stdlib cache,
and graph_node JSON schemas into ios/, and optionally build for Simulator or Device.

Options:
  (default on macOS)    Build device (aarch64-apple-ios) + simulator (aarch64-apple-ios-sim)
                        into SubverseCore.xcframework, generate Swift bindings, sync cache & schemas
  --sim-only            Build iOS Simulator target only (faster local UI iteration on Mac)
  --device-only         Build physical iOS device (aarch64-apple-ios) target only
  --intel-sim           Also include x86_64-apple-ios simulator slice (for Intel Macs)
  --bindings-only       Generate Swift UniFFI bindings from host libsubverse_core (.so/.dylib)
                        and sync cache/schemas only (runs on Linux or macOS without Xcode)
  --build-sim           After syncing, generate Subverse.xcodeproj (via xcodegen) and run
                        xcodebuild for the iOS Simulator
  -h, --help            Show this help message
EOF
}

HOST_OS="$(uname -s)"
BUILD_DEVICE=1
BUILD_ARM64_SIM=1
BUILD_X86_64_SIM=0
BINDINGS_ONLY=0
RUN_XCODEBUILD_SIM=0

if [ "${HOST_OS}" != "Darwin" ]; then
  BINDINGS_ONLY=1
fi

while [ "$#" -gt 0 ]; do
  case "$1" in
    --sim-only)
      BUILD_DEVICE=0
      BUILD_ARM64_SIM=1
      ;;
    --device-only)
      BUILD_DEVICE=1
      BUILD_ARM64_SIM=0
      BUILD_X86_64_SIM=0
      ;;
    --intel-sim)
      BUILD_X86_64_SIM=1
      ;;
    --bindings-only)
      BINDINGS_ONLY=1
      ;;
    --build-sim)
      BINDINGS_ONLY=0
      RUN_XCODEBUILD_SIM=1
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
IOS_DIR="${REPO_ROOT}/ios"
IOS_FFI_DIR="${IOS_DIR}/Subverse/FFI"
IOS_RES_DIR="${IOS_DIR}/Subverse/Resources"
IOS_FW_DIR="${IOS_DIR}/Frameworks"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export CARGO_HOME="/home/v/.cargo"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

export IPHONEOS_DEPLOYMENT_TARGET="${IPHONEOS_DEPLOYMENT_TARGET:-17.0}"

mkdir -p "${IOS_FFI_DIR}" "${IOS_RES_DIR}" "${IOS_FW_DIR}"

if [ "${BINDINGS_ONLY}" -eq 1 ]; then
  echo "==> [1/4] Building host subverse_core library for UniFFI metadata extraction..."
  (cd "${CORE_DIR}" && cargo build --lib)
  if [ "${HOST_OS}" = "Darwin" ]; then
    BINDGEN_LIB="${CORE_DIR}/target/debug/libsubverse_core.dylib"
  else
    BINDGEN_LIB="${CORE_DIR}/target/debug/libsubverse_core.so"
  fi
else
  if [ "${HOST_OS}" != "Darwin" ]; then
    echo "Error: Cross-compiling iOS static libraries and .xcframework requires macOS + Xcode." >&2
    echo "       Use --bindings-only on Linux to regenerate Swift bindings and bundle resources." >&2
    exit 1
  fi

  TARGETS=()
  if [ "${BUILD_DEVICE}" -eq 1 ]; then
    TARGETS+=("aarch64-apple-ios")
  fi
  if [ "${BUILD_ARM64_SIM}" -eq 1 ]; then
    TARGETS+=("aarch64-apple-ios-sim")
  fi
  if [ "${BUILD_X86_64_SIM}" -eq 1 ]; then
    TARGETS+=("x86_64-apple-ios")
  fi

  echo "==> [1/5] Cross-compiling libsubverse_core.a for iOS (${TARGETS[*]})..."
  cd "${CORE_DIR}"
  for tgt in "${TARGETS[@]}"; do
    cargo build --release --lib --target "${tgt}"
  done
  BINDGEN_LIB="${CORE_DIR}/target/${TARGETS[0]}/release/libsubverse_core.a"
fi

echo "==> [2] Generating Swift UniFFI bindings..."
if [ ! -x "${BINDGEN_BIN}" ]; then
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml"
else
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml" --quiet
fi

STAGE_DIR="$(mktemp -d)"
trap 'rm -rf "${STAGE_DIR}"' EXIT

(cd "${CORE_DIR}" && "${BINDGEN_BIN}" generate \
  --library "${BINDGEN_LIB}" \
  --crate subverse_core \
  --metadata-no-deps \
  --language swift \
  --config "${CORE_DIR}/uniffi.toml" \
  --out-dir "${STAGE_DIR}" \
  --no-format)

cp -f "${STAGE_DIR}/SubverseCore.swift" "${IOS_FFI_DIR}/SubverseCore.swift"

HEADERS_STAGE="${STAGE_DIR}/headers"
mkdir -p "${HEADERS_STAGE}"
cp -f "${STAGE_DIR}/subverse_coreFFI.h" "${HEADERS_STAGE}/subverse_coreFFI.h"
cp -f "${STAGE_DIR}/subverse_coreFFI.modulemap" "${HEADERS_STAGE}/module.modulemap"

# Keep a reference copy of the C header/modulemap in FFI/ (ignored or useful for inspection)
cp -f "${STAGE_DIR}/subverse_coreFFI.h" "${IOS_FFI_DIR}/subverse_coreFFI.h"
cp -f "${STAGE_DIR}/subverse_coreFFI.modulemap" "${IOS_FFI_DIR}/module.modulemap"

if [ "${BINDINGS_ONLY}" -eq 0 ]; then
  echo "==> [3/5] Packaging SubverseCore.xcframework..."
  rm -rf "${IOS_FW_DIR}/SubverseCore.xcframework"
  XC_ARGS=()

  if [ "${BUILD_DEVICE}" -eq 1 ]; then
    XC_ARGS+=(-library "${CORE_DIR}/target/aarch64-apple-ios/release/libsubverse_core.a" -headers "${HEADERS_STAGE}")
  fi

  if [ "${BUILD_ARM64_SIM}" -eq 1 ] && [ "${BUILD_X86_64_SIM}" -eq 1 ]; then
    FAT_SIM_DIR="${STAGE_DIR}/fat-sim"
    mkdir -p "${FAT_SIM_DIR}"
    lipo -create \
      "${CORE_DIR}/target/aarch64-apple-ios-sim/release/libsubverse_core.a" \
      "${CORE_DIR}/target/x86_64-apple-ios/release/libsubverse_core.a" \
      -output "${FAT_SIM_DIR}/libsubverse_core.a"
    XC_ARGS+=(-library "${FAT_SIM_DIR}/libsubverse_core.a" -headers "${HEADERS_STAGE}")
  elif [ "${BUILD_ARM64_SIM}" -eq 1 ]; then
    XC_ARGS+=(-library "${CORE_DIR}/target/aarch64-apple-ios-sim/release/libsubverse_core.a" -headers "${HEADERS_STAGE}")
  elif [ "${BUILD_X86_64_SIM}" -eq 1 ]; then
    XC_ARGS+=(-library "${CORE_DIR}/target/x86_64-apple-ios/release/libsubverse_core.a" -headers "${HEADERS_STAGE}")
  fi

  xcodebuild -create-xcframework "${XC_ARGS[@]}" -output "${IOS_FW_DIR}/SubverseCore.xcframework"
fi

echo "==> Syncing kcats stdlib blob cache into iOS bundle resources..."
CACHE_SRC="${KCATS_CACHE_SRC:-${HOME}/.local/share/kcats/cache}"
RES_CACHE_DIR="${IOS_RES_DIR}/cache"
rm -rf "${RES_CACHE_DIR}"
mkdir -p "${RES_CACHE_DIR}"
if [ -d "${CACHE_SRC}" ]; then
  find "${CACHE_SRC}" -maxdepth 1 \( -type f -o -type l \) ! -name '.*' -exec cp -aL {} "${RES_CACHE_DIR}/" \;
  if command -v sha256sum >/dev/null 2>&1; then
    HASH_CMD="sha256sum"
  else
    HASH_CMD="shasum -a 256"
  fi
  (cd "${RES_CACHE_DIR}" && LC_ALL=C find . -maxdepth 1 -type f | LC_ALL=C sort | xargs ${HASH_CMD} | ${HASH_CMD} | awk '{print $1}') \
    > "${IOS_RES_DIR}/cache_stamp.txt"
else
  echo "Warning: kcats stdlib cache not found at ${CACHE_SRC}; build kcats first on this host." >&2
fi

echo "==> Syncing core graph_node JSON schemas into iOS bundle resources..."
if [ -z "${SCHEMAS_SRC:-}" ]; then
  if [ -d "${REPO_ROOT}/../graph_node/schemas" ]; then
    SCHEMAS_SRC="${REPO_ROOT}/../graph_node/schemas"
  elif [ -d "/home/jweiss/workspace/graph_node/schemas" ]; then
    SCHEMAS_SRC="/home/jweiss/workspace/graph_node/schemas"
  else
    SCHEMAS_SRC=""
  fi
fi
RES_SCHEMAS_DIR="${IOS_RES_DIR}/schemas"
rm -rf "${RES_SCHEMAS_DIR}"
mkdir -p "${RES_SCHEMAS_DIR}"
if [ -n "${SCHEMAS_SRC}" ] && [ -d "${SCHEMAS_SRC}" ]; then
  cp -f "${SCHEMAS_SRC}"/*.json "${RES_SCHEMAS_DIR}/"
else
  echo "Warning: graph_node schemas dir not found (set SCHEMAS_SRC=/path/to/graph_node/schemas)." >&2
fi

if [ "${BINDINGS_ONLY}" -eq 0 ] && command -v xcodegen >/dev/null 2>&1; then
  echo "==> Generating Subverse.xcodeproj via xcodegen..."
  (cd "${IOS_DIR}" && xcodegen generate)
fi

if [ "${RUN_XCODEBUILD_SIM}" -eq 1 ]; then
  echo "==> Building Subverse.app for iOS Simulator..."
  (cd "${IOS_DIR}" && xcodebuild \
    -project Subverse.xcodeproj \
    -scheme Subverse \
    -sdk iphonesimulator \
    -configuration Debug \
    CODE_SIGNING_ALLOWED=NO \
    build)
fi

echo "==> Done! Swift bindings and resources synced under ${IOS_DIR}."
