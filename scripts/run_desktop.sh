#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: run_desktop.sh [--build-only|-b] [--debug|-d|--release|-r] [CARGO_ARGS...]

Build and launch Subverse Desktop (defaults to optimized --release build).

Options:
  -b, --build-only   Build the subverse-desktop binary without launching it
  -d, --debug        Build/run the debug profile instead of release
  -r, --release      Build/run the release profile (default)
  -h, --help         Show this help message
EOF
}

BUILD_ONLY=0
PROFILE_DIR="release"
CARGO_ARGS=()

while [ "$#" -gt 0 ]; do
  case "$1" in
    -b|--build-only)
      BUILD_ONLY=1
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    -d|--debug)
      PROFILE_DIR="debug"
      ;;
    -r|--release)
      PROFILE_DIR="release"
      ;;
    *)
      CARGO_ARGS+=("$1")
      ;;
  esac
  shift
done

if [ "${PROFILE_DIR}" = "release" ]; then
  CARGO_ARGS=(--release "${CARGO_ARGS[@]+${CARGO_ARGS[@]}}")
fi

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/desktop"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export CARGO_HOME="${CARGO_HOME:-/home/v/.cargo}"
  export PATH="/home/v/.cargo/bin:${PATH}"
elif [ -d "${HOME}/.cargo/bin" ] && ! command -v cargo >/dev/null 2>&1; then
  export PATH="${HOME}/.cargo/bin:${PATH}"
fi

if [ ! -x "/home/v/.cargo/bin/sccache" ] && [ -z "${CARGO_BUILD_RUSTC_WRAPPER+x}" ]; then
  export CARGO_BUILD_RUSTC_WRAPPER=""
fi

cd "${DESKTOP_DIR}"
if [ "${BUILD_ONLY}" -eq 1 ]; then
  cargo build ${CARGO_ARGS[@]+"${CARGO_ARGS[@]}"}
  echo "Built binary: ${DESKTOP_DIR}/target/${PROFILE_DIR}/subverse-desktop"
else
  exec cargo run ${CARGO_ARGS[@]+"${CARGO_ARGS[@]}"}
fi
