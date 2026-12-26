#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: sync_apple.sh [OPTION...]

Cross-compile libsubverse_core.a for Apple platforms, generate Swift UniFFI
bindings, package apple/Frameworks/SubverseCoreFFI.xcframework, and sync the
kcats stdlib cache and graph_node JSON schemas into apple/Resources/.

Options:
  (default)        Build macOS (aarch64-apple-darwin) + iOS Simulator (aarch64-apple-ios-sim)
  --all, --device  Build macOS + iOS Simulator + iOS Device (aarch64-apple-ios)
  --ios-only       Build iOS Device + iOS Simulator only
  --macos-only     Build macOS (aarch64-apple-darwin) only
  --debug          Build Rust debug profile (faster incremental dev loop)
  --release        Build Rust release profile (default)
  --no-xcodegen    Skip running xcodegen even if installed
  -h, --help       Show this help message
EOF
}

BUILD_MACOS=1
BUILD_IOS_SIM=1
BUILD_IOS_DEV=0
RUST_PROFILE="release"
RUN_XCODEGEN=1

while [ "$#" -gt 0 ]; do
  case "$1" in
    --all|--device)
      BUILD_MACOS=1
      BUILD_IOS_SIM=1
      BUILD_IOS_DEV=1
      ;;
    --ios-only)
      BUILD_MACOS=0
      BUILD_IOS_SIM=1
      BUILD_IOS_DEV=1
      ;;
    --macos-only)
      BUILD_MACOS=1
      BUILD_IOS_SIM=0
      BUILD_IOS_DEV=0
      ;;
    --debug)
      RUST_PROFILE="debug"
      ;;
    --release)
      RUST_PROFILE="release"
      ;;
    --no-xcodegen)
      RUN_XCODEGEN=0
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

export PATH="${HOME}/.cargo/bin:${HOME}/.local/bin:/opt/homebrew/bin:/usr/local/bin:${PATH}"

# Override Linux workstation sccache path in .cargo/config.toml when absent on macOS.
if [ ! -x "/home/v/.cargo/bin/sccache" ]; then
  if command -v sccache >/dev/null 2>&1; then
    export CARGO_BUILD_RUSTC_WRAPPER="$(command -v sccache)"
  else
    export CARGO_BUILD_RUSTC_WRAPPER=""
  fi
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CORE_DIR="${REPO_ROOT}/subverse_core"
BINDGEN_DIR="${REPO_ROOT}/tools/uniffi_bindgen"
BINDGEN_BIN="${BINDGEN_DIR}/target/release/uniffi-bindgen"
APPLE_DIR="${REPO_ROOT}/apple"
FFI_SWIFT_DIR="${APPLE_DIR}/SubverseKit/Sources/SubverseCoreFFI"
XCFRAMEWORK_OUT="${APPLE_DIR}/Frameworks/SubverseCoreFFI.xcframework"
STAGE_DIR="$(mktemp -d "${TMPDIR:-/tmp}/subverse_apple_sync.XXXXXX")"
trap 'rm -rf "${STAGE_DIR}"' EXIT

"${REPO_ROOT}/scripts/sync_icons.sh"

CARGO_PROFILE_ARG=()
if [ "${RUST_PROFILE}" = "release" ]; then
  CARGO_PROFILE_ARG=(--release)
fi

TARGETS=()
[ "${BUILD_MACOS}" -eq 1 ] && TARGETS+=("aarch64-apple-darwin")
[ "${BUILD_IOS_SIM}" -eq 1 ] && TARGETS+=("aarch64-apple-ios-sim")
[ "${BUILD_IOS_DEV}" -eq 1 ] && TARGETS+=("aarch64-apple-ios")

if [ "${#TARGETS[@]}" -eq 0 ]; then
  echo "Error: no Apple targets selected." >&2
  exit 1
fi

echo "==> [1/5] Building libsubverse_core.a (${RUST_PROFILE}) for: ${TARGETS[*]}..."
cd "${CORE_DIR}"
for target in "${TARGETS[@]}"; do
  case "${target}" in
    aarch64-apple-ios|aarch64-apple-ios-sim)
      IPHONEOS_DEPLOYMENT_TARGET=18.0 cargo build ${CARGO_PROFILE_ARG[@]+"${CARGO_PROFILE_ARG[@]}"} --lib --target "${target}"
      ;;
    aarch64-apple-darwin)
      MACOSX_DEPLOYMENT_TARGET=15.0 cargo build ${CARGO_PROFILE_ARG[@]+"${CARGO_PROFILE_ARG[@]}"} --lib --target "${target}"
      ;;
  esac
done

FIRST_TARGET="${TARGETS[0]}"
BINDGEN_LIB="${CORE_DIR}/target/${FIRST_TARGET}/${RUST_PROFILE}/libsubverse_core.a"

echo "==> [2/5] Generating Swift UniFFI bindings..."
if [ ! -x "${BINDGEN_BIN}" ]; then
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml"
else
  cargo build --release --manifest-path "${BINDGEN_DIR}/Cargo.toml" --quiet
fi

RAW_BINDINGS="${STAGE_DIR}/bindings"
mkdir -p "${RAW_BINDINGS}"
"${BINDGEN_BIN}" generate \
  --library "${BINDGEN_LIB}" \
  --crate subverse_core \
  --metadata-no-deps \
  --language swift \
  --config "${CORE_DIR}/uniffi.toml" \
  --out-dir "${RAW_BINDINGS}" \
  --no-format

mkdir -p "${FFI_SWIFT_DIR}"
rm -f "${FFI_SWIFT_DIR}"/*.swift
cp -f "${RAW_BINDINGS}"/*.swift "${FFI_SWIFT_DIR}/"

HEADERS_DIR="${STAGE_DIR}/headers"
mkdir -p "${HEADERS_DIR}"
cp -f "${RAW_BINDINGS}"/*.h "${HEADERS_DIR}/"
MODULEMAP_SRC="$(find "${RAW_BINDINGS}" -maxdepth 1 -name '*.modulemap' | head -n 1)"
if [ -z "${MODULEMAP_SRC}" ]; then
  echo "Error: UniFFI did not emit a .modulemap file in ${RAW_BINDINGS}" >&2
  exit 1
fi
cp -f "${MODULEMAP_SRC}" "${HEADERS_DIR}/module.modulemap"

echo "==> [3/5] Packaging ${XCFRAMEWORK_OUT}..."
mkdir -p "$(dirname "${XCFRAMEWORK_OUT}")"
rm -rf "${XCFRAMEWORK_OUT}"
XCF_ARGS=()
for target in "${TARGETS[@]}"; do
  XCF_ARGS+=(-library "${CORE_DIR}/target/${target}/${RUST_PROFILE}/libsubverse_core.a" -headers "${HEADERS_DIR}")
done
xcodebuild -create-xcframework "${XCF_ARGS[@]}" -output "${XCFRAMEWORK_OUT}"

echo "==> [4/5] Syncing kcats stdlib blob cache into apple/Resources/cache..."
CACHE_CANDIDATES=(
  "${KCATS_CACHE:-}"
  "${HOME}/Library/Application Support/org.skyrod.kcats/cache"
  "${HOME}/.local/share/kcats/cache"
)
CACHE_SRC=""
for cand in "${CACHE_CANDIDATES[@]}"; do
  if [ -n "${cand}" ] && [ -d "${cand}" ] && [ -n "$(find "${cand}" -maxdepth 1 -type f ! -name '.*' -print -quit)" ]; then
    CACHE_SRC="${cand}"
    break
  fi
done
if [ -z "${CACHE_SRC}" ]; then
  echo "Error: could not locate compiled kcats stdlib cache in: ${CACHE_CANDIDATES[*]}" >&2
  exit 1
fi
ASSETS_CACHE_DIR="${APPLE_DIR}/Resources/cache"
rm -rf "${ASSETS_CACHE_DIR}"
mkdir -p "${ASSETS_CACHE_DIR}"
find "${CACHE_SRC}" -maxdepth 1 \( -type f -o -type l \) ! -name '.*' -exec cp -aL {} "${ASSETS_CACHE_DIR}/" \;
(cd "${ASSETS_CACHE_DIR}" && LC_ALL=C find . -maxdepth 1 -type f | LC_ALL=C sort | xargs shasum -a 256 | shasum -a 256 | awk '{print $1}') \
  > "${APPLE_DIR}/Resources/cache_stamp.txt"

echo "==> [5/5] Syncing core graph_node JSON schemas into apple/Resources/schemas..."
SCHEMAS_CANDIDATES=(
  "${SCHEMAS_SRC:-}"
  "${REPO_ROOT}/../graph_node/schemas"
  "${REPO_ROOT}/../graph/schemas"
  "${REPO_ROOT}/android/app/src/main/assets/schemas"
)
SCHEMAS_DIR=""
for cand in "${SCHEMAS_CANDIDATES[@]}"; do
  if [ -n "${cand}" ] && [ -d "${cand}" ] && [ -n "$(find "${cand}" -maxdepth 1 -name '*.json' -print -quit)" ]; then
    SCHEMAS_DIR="${cand}"
    break
  fi
done
if [ -z "${SCHEMAS_DIR}" ]; then
  echo "Error: could not locate graph_node JSON schemas." >&2
  exit 1
fi
ASSETS_SCHEMAS_DIR="${APPLE_DIR}/Resources/schemas"
rm -rf "${ASSETS_SCHEMAS_DIR}"
mkdir -p "${ASSETS_SCHEMAS_DIR}"
cp -f "${SCHEMAS_DIR}"/*.json "${ASSETS_SCHEMAS_DIR}/"

if [ "${RUN_XCODEGEN}" -eq 1 ] && [ -f "${APPLE_DIR}/project.yml" ]; then
  if command -v xcodegen >/dev/null 2>&1; then
    echo "==> Generating Xcode project via xcodegen..."
    (cd "${APPLE_DIR}" && xcodegen generate --spec project.yml)
  else
    echo "==> Note: xcodegen not found on PATH; skipping .xcodeproj generation."
  fi
fi

echo "==> Done! Synced Swift bindings, XCFramework (${TARGETS[*]}), stdlib cache, and schemas into ${APPLE_DIR}."
