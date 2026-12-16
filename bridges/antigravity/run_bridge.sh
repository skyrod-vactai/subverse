#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
VENV_PY="${SCRIPT_DIR}/.venv/bin/python"
HEADLESS_BIN="${HEADLESS_BIN:-}"
if [[ -z "${HEADLESS_BIN}" ]]; then
  RELEASE_BIN="${REPO_ROOT}/headless/target/release/subverse"
  DEBUG_BIN="${REPO_ROOT}/headless/target/debug/subverse"
  if [[ -x "${RELEASE_BIN}" && ( ! -x "${DEBUG_BIN}" || "${RELEASE_BIN}" -nt "${DEBUG_BIN}" ) ]]; then
    HEADLESS_BIN="${RELEASE_BIN}"
  else
    HEADLESS_BIN="${DEBUG_BIN}"
  fi
fi
DATA_DIR="${SUBVERSE_BRIDGE_DATA_DIR:-${SCRIPT_DIR}/.bridge_data}"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export CARGO_HOME="${CARGO_HOME:-/home/v/.cargo}"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

if [[ ! -x "${VENV_PY}" ]]; then
  echo "Missing ${VENV_PY}. Run uv venv + pip install first." >&2
  exit 1
fi

if [[ ! -x "${HEADLESS_BIN}" ]]; then
  echo "Building subverse headless binary..." >&2
  (cd "${REPO_ROOT}" && cargo build --manifest-path headless/Cargo.toml)
fi

export PYTHONPATH="${SCRIPT_DIR}${PYTHONPATH:+:${PYTHONPATH}}"
exec "${VENV_PY}" -m antigravity_bridge.bridge \
  --headless-bin "${HEADLESS_BIN}" \
  --data-dir "${DATA_DIR}" \
  --workspace "subverse=/home/v/workspace/subverse" \
  --workspace "kcats=/home/v/workspace/kcats" \
  --workspace "graph_node=/home/jweiss/workspace/graph_node" \
  --workspace "homeassistant=/home/jweiss/workspace/homeassistant" \
  "$@"
