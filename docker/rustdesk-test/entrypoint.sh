#!/usr/bin/env bash
set -euo pipefail

export DISPLAY=":1"
export HOME="/home/rustdesk"
export LANG="C.utf8"
export LC_ALL="C.utf8"

Xvfb :1 -screen 0 1280x800x24 -shmem -nolisten tcp -ac +extension RANDR +extension DAMAGE +extension XFIXES +extension XTEST &
XVFB_PID=$!

cleanup() {
  pkill -P "${RUSTDESK_PID:-0}" 2>/dev/null || true
  kill "${RUSTDESK_PID:-}" "${XVFB_PID:-}" 2>/dev/null || true
}
trap cleanup EXIT INT TERM

for _ in $(seq 1 50); do
  if [ -S /tmp/.X11-unix/X1 ]; then
    break
  fi
  sleep 0.1
done

if [ ! -S /tmp/.X11-unix/X1 ]; then
  echo "Xvfb failed to start on :1" >&2
  exit 1
fi

# Wait for optional hbbs public key file before configuring rendezvous.
if [ -n "${RUSTDESK_KEY_FILE:-}" ]; then
  for _ in $(seq 1 30); do
    if [ -s "${RUSTDESK_KEY_FILE}" ]; then
      break
    fi
    sleep 0.5
  done
fi

mkdir -p "${HOME}/.config/rustdesk"

# Bootstrap configuration and permanent password as root (which `--password` requires),
# then stop the temporary root `--server` so the long-lived `--server` can run as UID 10001
# and spawn `rustdesk --cm` directly on demand without systemd-logind.
dbus-run-session -- rustdesk --server >/tmp/rustdesk-bootstrap.log 2>&1 &
BOOT_PID=$!

for _ in $(seq 1 30); do
  if PEER_ID="$(rustdesk --get-id 2>/dev/null)" && [ -n "${PEER_ID}" ]; then
    break
  fi
  sleep 0.5
done

if [ -n "${RUSTDESK_RENDEZVOUS_SERVER:-}" ]; then
  rustdesk --option custom-rendezvous-server "${RUSTDESK_RENDEZVOUS_SERVER}" || true
fi
if [ -n "${RUSTDESK_RELAY_SERVER:-}" ]; then
  rustdesk --option relay-server "${RUSTDESK_RELAY_SERVER}" || true
fi

KEY_VAL="${RUSTDESK_KEY:-}"
if [ -z "${KEY_VAL}" ] && [ -n "${RUSTDESK_KEY_FILE:-}" ] && [ -s "${RUSTDESK_KEY_FILE}" ]; then
  KEY_VAL="$(tr -d ' \t\r\n' < "${RUSTDESK_KEY_FILE}")"
fi
if [ -n "${KEY_VAL}" ]; then
  rustdesk --option key "${KEY_VAL}" || true
fi

rustdesk --option enable-lan-discovery N || true
rustdesk --option enable-audio N || true
rustdesk --option allow-remove-wallpaper N || true
rustdesk --option verification-method use-permanent-password || true
rustdesk --option approve-mode password || true
rustdesk --option hide-cm Y || true
rustdesk --option direct-server Y || true

if [ -n "${RUSTDESK_PASSWORD:-}" ]; then
  rustdesk --password "${RUSTDESK_PASSWORD}" || true
fi

pkill -P "${BOOT_PID}" 2>/dev/null || true
kill "${BOOT_PID}" 2>/dev/null || true
wait "${BOOT_PID}" 2>/dev/null || true
pkill -x rustdesk 2>/dev/null || true
sleep 0.5

rm -rf /tmp/RustDesk-0 /tmp/rustdesk-peer-id
chown -R rustdesk:rustdesk /home/rustdesk

su -s /bin/bash rustdesk -c '
  export DISPLAY=":1" HOME="/home/rustdesk" LANG="C.utf8" LC_ALL="C.utf8"
  xsetroot -solid "#141916" || true
  openbox &
  xclock -digital -update 1 -geometry 220x80+40+40 &
  glxgears -geometry 360x360+860+40 >/tmp/glxgears.log 2>&1 &
  xterm -u8 -fa "NanumGothicCoding" -fs 12 -geometry 90x26+40+150 -e bash -lc "echo rustdesk-test-ready; exec bash" &
'

su -s /bin/bash rustdesk -c '
  export DISPLAY=":1" HOME="/home/rustdesk" LANG="C.utf8" LC_ALL="C.utf8"
  exec dbus-run-session -- rustdesk --server
' &
RUSTDESK_PID=$!

PEER_ID=""
for _ in $(seq 1 30); do
  if PEER_ID="$(su -s /bin/bash rustdesk -c 'HOME=/home/rustdesk rustdesk --get-id' 2>/dev/null)" && [[ "${PEER_ID}" =~ ^[0-9]+$ ]]; then
    break
  fi
  sleep 0.5
done

# Ensure direct TCP listener (:21118 / 0x527E) is bound after startup.
for _ in $(seq 1 20); do
  if grep -q ':527E ' /proc/net/tcp /proc/net/tcp6 2>/dev/null; then
    break
  fi
  su -s /bin/bash rustdesk -c 'HOME=/home/rustdesk rustdesk --option direct-server N' >/dev/null 2>&1 || true
  sleep 0.2
  su -s /bin/bash rustdesk -c 'HOME=/home/rustdesk rustdesk --option direct-server Y' >/dev/null 2>&1 || true
  sleep 0.5
done

printf '%s\n' "${PEER_ID:-unknown}" > /tmp/rustdesk-peer-id
echo "rustdesk-test ready (ID: ${PEER_ID:-unknown})"
wait "${RUSTDESK_PID}"
