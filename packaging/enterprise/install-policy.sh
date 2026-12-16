#!/usr/bin/env bash
set -euo pipefail

POLICY_DIR="/etc/quasar-terminal"
POLICY_FILE="${POLICY_DIR}/policy.json"

PRESET=""
DISABLE_VNC=0
DISABLE_RDP=0
DISABLE_SCANNERS=0
DISABLE_LOCAL_SERVERS=0
DISABLE_AI=0
DISABLE_UPDATES=0
HIDE_DISABLED_UI=0
RESET=0

usage() {
  cat <<'EOF'
Usage: sudo ./install-policy.sh [OPTIONS]

Options:
  --preset <none|ssh-only|airgapped>  Set baseline policy preset
  --disable-vnc                       Disable VNC connections
  --disable-rdp                       Disable RDP connections
  --disable-scanners                  Disable network scanner, ping, traceroute, and Wake-on-LAN
  --disable-local-servers             Disable embedded local servers
  --disable-ai                        Disable AI terminal assistant
  --disable-updates                   Disable automatic update checks
  --hide-disabled-ui                  Hide disabled controls instead of greying them out
  --reset                             Remove /etc/quasar-terminal/policy.json
  -h, --help                          Show this help message
EOF
}

while [ "$#" -gt 0 ]; do
  case "$1" in
    --preset)
      shift
      [ "$#" -gt 0 ] || { echo "Error: --preset requires a value" >&2; exit 1; }
      case "$1" in
        none|ssh-only|airgapped) PRESET="$1" ;;
        *) echo "Error: invalid preset '$1' (expected none, ssh-only, or airgapped)" >&2; exit 1 ;;
      esac
      ;;
    --disable-vnc) DISABLE_VNC=1 ;;
    --disable-rdp) DISABLE_RDP=1 ;;
    --disable-scanners) DISABLE_SCANNERS=1 ;;
    --disable-local-servers) DISABLE_LOCAL_SERVERS=1 ;;
    --disable-ai) DISABLE_AI=1 ;;
    --disable-updates) DISABLE_UPDATES=1 ;;
    --hide-disabled-ui) HIDE_DISABLED_UI=1 ;;
    --reset) RESET=1 ;;
    -h|--help) usage; exit 0 ;;
    *) echo "Error: unknown option '$1'" >&2; usage >&2; exit 1 ;;
  esac
  shift
done

if [ "$(id -u)" -ne 0 ]; then
  echo "Error: root privileges are required (run with sudo)." >&2
  exit 1
fi

if [ "$RESET" -eq 1 ]; then
  if [ -f "$POLICY_FILE" ]; then
    rm -f "$POLICY_FILE"
    echo "Removed enterprise policy file: $POLICY_FILE"
  else
    echo "Enterprise policy file does not exist: $POLICY_FILE"
  fi
  exit 0
fi

FIELDS=()
[ -n "$PRESET" ] && FIELDS+=("  \"preset\": \"${PRESET}\"")
[ "$HIDE_DISABLED_UI" -eq 1 ] && FIELDS+=("  \"hide_disabled_ui\": true")
[ "$DISABLE_VNC" -eq 1 ] && FIELDS+=("  \"allow_vnc\": false")
[ "$DISABLE_RDP" -eq 1 ] && FIELDS+=("  \"allow_rdp\": false")
if [ "$DISABLE_SCANNERS" -eq 1 ]; then
  FIELDS+=("  \"allow_network_scanner\": false")
  FIELDS+=("  \"allow_ping\": false")
  FIELDS+=("  \"allow_traceroute\": false")
  FIELDS+=("  \"allow_wol\": false")
fi
[ "$DISABLE_LOCAL_SERVERS" -eq 1 ] && FIELDS+=("  \"allow_local_servers\": false")
[ "$DISABLE_AI" -eq 1 ] && FIELDS+=("  \"allow_ai_assistant\": false")
[ "$DISABLE_UPDATES" -eq 1 ] && FIELDS+=("  \"allow_auto_update\": false")

if [ "${#FIELDS[@]}" -eq 0 ]; then
  echo "Error: no policy options provided." >&2
  usage >&2
  exit 1
fi

install -d -m 0755 -o root -g root "$POLICY_DIR"
TMP_FILE="$(mktemp "${POLICY_DIR}/.policy.json.XXXXXX")"
trap 'rm -f "$TMP_FILE"' EXIT

{
  echo "{"
  last_idx=$(( ${#FIELDS[@]} - 1 ))
  for i in "${!FIELDS[@]}"; do
    if [ "$i" -lt "$last_idx" ]; then
      printf '%s,\n' "${FIELDS[$i]}"
    else
      printf '%s\n' "${FIELDS[$i]}"
    fi
  done
  echo "}"
} > "$TMP_FILE"

chown 0:0 "$TMP_FILE"
chmod 0644 "$TMP_FILE"
mv -f "$TMP_FILE" "$POLICY_FILE"
trap - EXIT

echo "Installed QUASAR Terminal enterprise policy at $POLICY_FILE (0644 root:root)."
