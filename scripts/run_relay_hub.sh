#!/usr/bin/env bash
set -euo pipefail

PORT="${SUBVERSE_RELAY_PORT:-41017}"
KCATS_BIN="${KCATS_BIN:-/home/v/workspace/kcats/target/debug/kcats}"
ADB_BIN="${ADB_BIN:-/home/v/Android/Sdk/platform-tools/adb}"
HUB_DB="${SUBVERSE_HUB_DB:-/tmp/subverse_relay_hub.db}"

if [ -x "${ADB_BIN}" ]; then
  for serial in $("${ADB_BIN}" devices | awk 'NR>1 && $2=="device" {print $1}'); do
    if [[ "${serial}" != emulator-* ]]; then
      echo "==> Setting USB adb reverse tcp:${PORT} -> tcp:${PORT} on physical device ${serial}"
      "${ADB_BIN}" -s "${serial}" reverse "tcp:${PORT}" "tcp:${PORT}" || true
    fi
  done
fi

LAN_IP="$(hostname -I 2>/dev/null | awk '{print $1}' || echo '127.0.0.1')"
echo "==> Starting Subverse libp2p Relay v2 + Kademlia Hub on [::]:${PORT} and 0.0.0.0:${PORT}"
echo "    - Public IPv6 DNS clients connect to: /dns6/home.jweiss.com/tcp/${PORT}"
echo "    - Android Emulator auto-connects to: /ip4/10.0.2.2/tcp/${PORT}"
echo "    - USB Phone (adb reverse) auto-connects to: /ip4/127.0.0.1/tcp/${PORT}"
echo "    - Wi-Fi LAN devices can connect to: /ip4/${LAN_IP}/tcp/${PORT}"

exec "${KCATS_BIN}" -p "
[[listen [\"/ip6/::/tcp/${PORT}\" \"/ip4/0.0.0.0/tcp/${PORT}\"]]
 [relay-server ✅]
 [mdns ✅]
 [db \"${HUB_DB}\"]]
peer-start
[addrs] 🔍 emit print
;; Keep the Relay + DHT actor alive continuously (~24.8 days)
2147483647 sleep
"
