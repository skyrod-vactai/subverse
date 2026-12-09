#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: run_desktop.sh [--build-only|-b] [CARGO_ARGS...]

Build and launch Subverse Desktop (or only build the binary with --build-only).

Options:
  -b, --build-only   Build the subverse-desktop binary without launching it
  -h, --help         Show this help message
EOF
}

BUILD_ONLY=0
PROFILE_DIR="debug"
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
    -r|--release)
      PROFILE_DIR="release"
      CARGO_ARGS+=("$1")
      ;;
    *)
      CARGO_ARGS+=("$1")
      ;;
  esac
  shift
done

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
DESKTOP_DIR="${REPO_ROOT}/desktop"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

cd "${DESKTOP_DIR}"
if [ "${BUILD_ONLY}" -eq 1 ]; then
  cargo build "${CARGO_ARGS[@]}"
  echo "Built binary: ${DESKTOP_DIR}/target/${PROFILE_DIR}/subverse-desktop"
else
  exec cargo run "${CARGO_ARGS[@]}"
fi
