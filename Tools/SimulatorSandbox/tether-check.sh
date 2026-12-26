#!/bin/bash
# Uses a booted simulator through Tether: screen, elements, a tap, a recording of the live
# frames. Run by measure.py with --then; it sets PROBE_UDID and PROBE_WORK.
#
#   measure.py probe <build> <work> --sandbox --then Tools/SimulatorSandbox/tether-check.sh <folder with tether>
set -u
bin="$1"
state="$(mktemp -d /tmp/sandbox-check.XXXXXX)"
run() { env -i HOME="$HOME" PATH=/usr/bin:/bin TETHER_MCP_SOCKET="$state/s" TETHER_MCP_NO_LAUNCH=1 "$bin/tether" "$@"; }
run serve --no-web --no-real-devices --virtual-devices ios --offer "$PROBE_UDID" --allow all --detached \
    --state-dir "$state/state" --socket "$state/s" > "$PROBE_WORK/tether-serve.log" 2>&1 &
server=$!
# The daemon outlives the command that started it, so it is stopped by its own socket.
trap 'pkill -f "tether-daemon --socket $state/s"; wait "$server" 2>/dev/null; rm -rf "$state"' EXIT
for _ in $(seq 1 60); do run devices >/dev/null 2>&1 && break; sleep 0.5; done
failed=0
step() {
    local name="$1"; shift
    if "$@" > "$PROBE_WORK/step.log" 2>&1; then echo "ok    $name"; else echo "FAILED $name"; head -5 "$PROBE_WORK/step.log"; failed=1; fi
}
documents="$(xcrun simctl get_app_container "$PROBE_UDID" dev.tether.sandboxprobe data)/Documents"
rm -f "$documents/taps" "$PROBE_WORK/tether.mov"
tapped() { for _ in $(seq 1 50); do [ "$(cat "$documents/taps" 2>/dev/null)" = "$1" ] && return 0; sleep 0.2; done; return 1; }
step "screenshot" run -d "$PROBE_UDID" screenshot -o "$PROBE_WORK/tether.png"
step "elements" run -d "$PROBE_UDID" elements --refs
grep -o 'Tapped [0-9]*' "$PROBE_WORK/step.log" | head -1
step "recording starts" run -d "$PROBE_UDID" record start --path "$PROBE_WORK/tether.mov"
step "tap" run -d "$PROBE_UDID" tap --x 190 --y 240
step "the app got the tap" tapped 1
step "recording ends" run -d "$PROBE_UDID" record stop
echo "recording: $(stat -f %z "$PROBE_WORK/tether.mov" 2>/dev/null || echo 0) bytes"
exit "$failed"
