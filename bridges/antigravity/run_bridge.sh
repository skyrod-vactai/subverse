#!/usr/bin/env bash
set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${SCRIPT_DIR}/../.." && pwd)"
VENV_DIR="${SCRIPT_DIR}/.venv"
VENV_PY="${VENV_DIR}/bin/python"

if [ -d "/home/v/.rustup" ] && [ -x "/home/v/.cargo/bin/cargo" ]; then
  export RUSTUP_HOME="/home/v/.rustup"
  export CARGO_HOME="${CARGO_HOME:-/home/v/.cargo}"
  export PATH="/home/v/.cargo/bin:${PATH}"
fi

UV_BIN="$(command -v uv || true)"
if [[ -z "${UV_BIN}" && -x "${HOME}/.local/bin/uv" ]]; then
  UV_BIN="${HOME}/.local/bin/uv"
fi

if [[ ! -x "${VENV_PY}" ]] || ! "${VENV_PY}" -c "import google.antigravity, antigravity_bridge" >/dev/null 2>&1; then
  echo "Bootstrapping Python virtualenv in ${VENV_DIR}..." >&2
  if [[ -n "${UV_BIN}" ]]; then
    if [[ ! -x "${VENV_PY}" ]]; then
      "${UV_BIN}" venv "${VENV_DIR}" >&2
    fi
    "${UV_BIN}" pip install --python "${VENV_PY}" -e "${SCRIPT_DIR}[dev]" >&2 \
      || "${UV_BIN}" pip install --python "${VENV_PY}" -e "${SCRIPT_DIR}" >&2
  else
    python3 -m venv "${VENV_DIR}" >&2
    "${VENV_PY}" -m pip install --upgrade pip >&2 || true
    "${VENV_PY}" -m pip install -e "${SCRIPT_DIR}[dev]" >&2 \
      || "${VENV_PY}" -m pip install -e "${SCRIPT_DIR}" >&2
  fi
fi

if [[ -z "${HEADLESS_BIN:-}" ]]; then
  PROFILE="${SUBVERSE_BRIDGE_PROFILE:-release}"
  HEADLESS_BIN="${REPO_ROOT}/headless/target/${PROFILE}/subverse"
  if command -v cargo >/dev/null 2>&1; then
    CARGO_PROFILE_ARGS=()
    if [[ "${PROFILE}" == "release" ]]; then
      CARGO_PROFILE_ARGS=(--release)
    fi
    if [[ ! -x "${HEADLESS_BIN}" ]]; then
      echo "Building subverse headless binary (${PROFILE})..." >&2
      (cd "${REPO_ROOT}" && cargo build "${CARGO_PROFILE_ARGS[@]}" --manifest-path headless/Cargo.toml >&2)
    else
      (cd "${REPO_ROOT}" && cargo build --quiet "${CARGO_PROFILE_ARGS[@]}" --manifest-path headless/Cargo.toml >&2)
    fi
  elif [[ ! -x "${HEADLESS_BIN}" ]]; then
    echo "Missing ${HEADLESS_BIN} and cargo is not in PATH." >&2
    exit 1
  fi
elif [[ ! -x "${HEADLESS_BIN}" ]]; then
  echo "Explicit HEADLESS_BIN=${HEADLESS_BIN} is not executable." >&2
  exit 1
fi

DEFAULT_XDG_DATA="${XDG_DATA_HOME:-${HOME}/.local/share}"
DATA_DIR="${SUBVERSE_BRIDGE_DATA_DIR:-${DEFAULT_XDG_DATA}/subverse_agy_bridge}"
LEGACY_DATA_DIR="${SCRIPT_DIR}/.bridge_data"
if [[ -z "${SUBVERSE_BRIDGE_DATA_DIR:-}" && ! -f "${DATA_DIR}/keystore.json" && -f "${LEGACY_DATA_DIR}/keystore.json" ]]; then
  echo "Migrating legacy bridge state from ${LEGACY_DATA_DIR} to ${DATA_DIR}..." >&2
  mkdir -p "${DATA_DIR}"
  cp -a "${LEGACY_DATA_DIR}/." "${DATA_DIR}/"
fi

export PYTHONPATH="${SCRIPT_DIR}${PYTHONPATH:+:${PYTHONPATH}}"
exec "${VENV_PY}" -m antigravity_bridge.bridge \
  --headless-bin "${HEADLESS_BIN}" \
  --data-dir "${DATA_DIR}" \
  --workspace "subverse=${REPO_ROOT}" \
  --workspace "kcats=/home/v/workspace/kcats" \
  --workspace "graph_node=/home/jweiss/workspace/graph_node" \
  --workspace "homeassistant=/home/jweiss/workspace/homeassistant" \
  "$@"
