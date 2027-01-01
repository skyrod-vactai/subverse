#!/usr/bin/env bash
set -euo pipefail

usage() {
  cat <<'EOF'
Usage: run_relay_hub.sh [--print-systemd] [-h|--help]

Start the dual-stack (IPv6 + IPv4, QUIC + TCP) Subverse libp2p Relay v2 + Kademlia DHT Hub.

Environment overrides:
  SUBVERSE_RELAY_PORT   UDP (QUIC) & TCP listen port (default: 41017)
  SUBVERSE_HUB_DB       Persistent SQLite DB path (default: ~/.local/share/subverse/relay_hub.db)
  KCATS_BIN             Path to compiled kcats binary (auto-detected if unset)

Options:
  --print-systemd       Print a ready-to-enable systemd user service unit and exit
  -h, --help            Show this help message
EOF
}

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PORT="${SUBVERSE_RELAY_PORT:-41017}"
DEFAULT_DATA_DIR="${XDG_DATA_HOME:-${HOME}/.local/share}/subverse"
HUB_DB="${SUBVERSE_HUB_DB:-${DEFAULT_DATA_DIR}/relay_hub.db}"

while [ "$#" -gt 0 ]; do
  case "$1" in
    --print-systemd)
      cat <<EOF
# Save to: ~/.config/systemd/user/subverse-relay-hub.service
# Enable & start (persists across reboots with loginctl enable-linger \$USER):
#   systemctl --user daemon-reload
#   systemctl --user enable --now subverse-relay-hub.service

[Unit]
Description=Subverse Dual-Stack libp2p Relay v2 & Kademlia Hub
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
ExecStart=${REPO_ROOT}/scripts/run_relay_hub.sh
Restart=always
RestartSec=5
Environment=SUBVERSE_RELAY_PORT=${PORT}
Environment=SUBVERSE_HUB_DB=${HUB_DB}

[Install]
WantedBy=default.target
EOF
      exit 0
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

if [ -z "${KCATS_BIN:-}" ]; then
  for cand in \
    "${REPO_ROOT}/../kcats/target/release/kcats" \
    "${REPO_ROOT}/../kcats/target/debug/kcats" \
    "/home/v/workspace/kcats/target/release/kcats" \
    "/home/v/workspace/kcats/target/debug/kcats" \
    "$(command -v kcats 2>/dev/null || true)"; do
    if [ -n "${cand}" ] && [ -x "${cand}" ]; then
      KCATS_BIN="${cand}"
      break
    fi
  done
fi

if [ -z "${KCATS_BIN:-}" ] || [ ! -x "${KCATS_BIN}" ]; then
  echo "Error: could not find executable kcats binary. Build ../kcats or set KCATS_BIN." >&2
  exit 1
fi

mkdir -p "$(dirname "${HUB_DB}")"

ADB_BIN="${ADB_BIN:-$(command -v adb 2>/dev/null || echo '/home/v/Android/Sdk/platform-tools/adb')}"
if [ -x "${ADB_BIN}" ]; then
  for serial in $("${ADB_BIN}" devices | awk 'NR>1 && $2=="device" {print $1}'); do
    if [[ "${serial}" != emulator-* ]]; then
      echo "==> Setting USB adb reverse tcp:${PORT} -> tcp:${PORT} on physical device ${serial}"
      "${ADB_BIN}" -s "${serial}" reverse "tcp:${PORT}" "tcp:${PORT}" || true
    fi
  done
fi

LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}' || true)"
if [ -z "${LAN_IP}" ] && command -v ipconfig >/dev/null 2>&1; then
  LAN_IP="$(ipconfig getifaddr en0 2>/dev/null || ipconfig getifaddr en1 2>/dev/null || true)"
fi
LAN_IP="${LAN_IP:-127.0.0.1}"

echo "==> Starting Subverse libp2p Relay v2 + Kademlia Hub (QUIC + TCP) on [::]:${PORT} and 0.0.0.0:${PORT}"
echo "    - Binary: ${KCATS_BIN}"
echo "    - Persistent DB: ${HUB_DB}"
echo "    - Public IPv6 QUIC clients connect to: /dns6/<your-relay-host>/udp/${PORT}/quic-v1"
echo "    - Public IPv6 TCP clients connect to:  /dns6/<your-relay-host>/tcp/${PORT}"
echo "    - Public IPv4 QUIC clients connect to: /dns4/<your-relay-host>/udp/${PORT}/quic-v1"
echo "    - Public IPv4 TCP clients connect to:  /dns4/<your-relay-host>/tcp/${PORT}"
echo "    - Android Emulator auto-connects to:   /ip4/10.0.2.2/tcp/${PORT}"
echo "    - USB Phone (adb reverse) connects:    /ip4/127.0.0.1/tcp/${PORT}"
echo "    - Wi-Fi LAN devices can connect to:    /ip4/${LAN_IP}/udp/${PORT}/quic-v1 (or /tcp/${PORT})"

exec "${KCATS_BIN}" -p "
[[listen [\"/ip6/::/udp/${PORT}/quic-v1\"
          \"/ip6/::/tcp/${PORT}\"
          \"/ip4/0.0.0.0/udp/${PORT}/quic-v1\"
          \"/ip4/0.0.0.0/tcp/${PORT}\"]]
 [relay-server ✅]
 [mdns ✅]
 [db \"${HUB_DB}\"]]
peer-start
[addrs] 🔍 emit print
;; Keep the Relay + DHT actor alive continuously (~24.8 days; systemd Restart=always re-launches)
2147483647 sleep
"
