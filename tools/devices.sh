#!/usr/bin/env bash
# Run a command with a simulated GPU and displays: Mesa's lavapipe as the only Vulkan driver,
# Xvfb for X11 ($DISPLAY), and a headless Weston for Wayland ($WAYLAND_DISPLAY). Both displays
# are 1920x1080 and private to this run. Used by `just test-devices` and `just devices`.
#
# DEVICES=host skips the simulation and uses this machine's own GPU and display.
set -uo pipefail

if [[ ${DEVICES:-sim} == host ]]; then
  exec "$@"
fi
if [[ -z ${MUDWRIGHT_LAVAPIPE_ICD:-} ]]; then
  echo "devices: MUDWRIGHT_LAVAPIPE_ICD is unset; run this inside the dev shell" >&2
  exit 1
fi

tmp=$(mktemp -d)
cleanup() {
  local pids
  pids=$(jobs -p)
  [[ -n $pids ]] && kill $pids 2>/dev/null
  wait 2>/dev/null
  rm -rf "$tmp"
}
trap cleanup EXIT

wait_for() { # wait_for <test args...>: up to 5 s
  for _ in $(seq 50); do
    test "$@" && return 0
    sleep 0.1
  done
  return 1
}

# X11: Xvfb picks a free display number and writes it to fd 3. Without -noreset, the server
# resets when its last client leaves, and a test that starts the platform again then finds no
# display.
Xvfb -displayfd 3 -screen 0 1920x1080x24 -nolisten tcp -noreset 3>"$tmp/display" >"$tmp/xvfb.log" 2>&1 &
if ! wait_for -s "$tmp/display"; then
  echo "devices: Xvfb didn't start" >&2
  cat "$tmp/xvfb.log" >&2
  exit 1
fi
export DISPLAY=":$(head -n 1 "$tmp/display")"

# Wayland: a headless Weston on a private socket.
export XDG_RUNTIME_DIR=${XDG_RUNTIME_DIR:-$tmp}
socket="mudwright-devices-$$"
weston --backend=headless --socket="$socket" --width=1920 --height=1080 --idle-time=0 \
  >"$tmp/weston.log" 2>&1 &
if ! wait_for -S "$XDG_RUNTIME_DIR/$socket"; then
  echo "devices: Weston didn't start" >&2
  cat "$tmp/weston.log" >&2
  exit 1
fi
export WAYLAND_DISPLAY=$socket

export VK_DRIVER_FILES=$MUDWRIGHT_LAVAPIPE_ICD
"$@"
