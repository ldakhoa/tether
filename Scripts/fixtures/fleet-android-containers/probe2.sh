#!/usr/bin/env bash
set -uo pipefail
image=$PROBE_IMAGE; work=$(mktemp -d); export HOME=$work ANDROID_USER_HOME=$work/.android ANDROID_ADB_SERVER_PORT=1 ADB_MDNS=0
mkdir -p "$work/.android" "$work/keys/misc/adb"; L=dev.tether.fleet.probe=1
adb=$(command -v adb || echo "$ANDROID_HOME/platform-tools/adb")
trap 'docker ps -aq --filter label=$L | xargs -r docker rm -f -v >/dev/null 2>&1; kill $(jobs -p) 2>/dev/null' EXIT
sudo -n modprobe binder_linux; docker pull -q "$image" || exit 1
"$adb" keygen "$work/.android/adbkey" 2>/dev/null; "$adb" version | head -2
cp "$work/.android/adbkey.pub" "$work/keys/misc/adb/adb_keys"; chmod 644 "$work/keys/misc/adb/adb_keys"
timeout 20 docker image inspect "$image" --format '{{.Architecture}} {{json .RepoDigests}}'
root() { timeout 40 docker exec "$n" /system/bin/sh -c "PATH=/system/bin:/system/xbin; $1" 2>&1; }
begin() { n=$1; shift
  docker create --name "$n" --label $L --cpus 2 --memory 3g --memory-swap 3g --hostname android -v "$n:/data" \
    --mount type=bind,src=/dev/null,dst=/system/xbin/su "$@" "$image" androidboot.redroid_width=1080 androidboot.redroid_height=2340 \
    androidboot.redroid_dpi=440 androidboot.redroid_gpu_mode=guest androidboot.use_memfd=true ro.adb.secure=1 ro.debuggable=0 >/dev/null || return 1
  docker cp -q "$work/keys/misc" "$n:/data/"; local t=$SECONDS; docker start "$n" >/dev/null || return 1
  until [[ $(root 'getprop sys.boot_completed') == 1 ]]; do
    if (( SECONDS - t > ${LIMIT:-100} )) || [[ $(docker inspect -f '{{.State.Running}}' "$n") != true ]]; then
      echo "$n DID NOT START in $((SECONDS - t)) s: $(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$n")"; docker logs --tail 15 "$n"; sudo -n dmesg | grep -iE 'init|binder' | tail -12; return 1; fi
    sleep 1; done; echo "$n STARTED in $((SECONDS - t)) s"; }
relay() { rm -f "$work/port"; python3 - "$n" "$work/port" <<'PY' &
import socket, subprocess, sys
s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(4); open(sys.argv[2], 'w').write(str(s.getsockname()[1]))
while True:
    c, _ = s.accept(); subprocess.Popen(['docker', 'exec', '-i', sys.argv[1], '/system/bin/nc', '127.0.0.1', '5555'], stdin=c, stdout=c); c.close()
PY
  sleep 1; s=127.0.0.1:$(cat "$work/port"); timeout 10 "$adb" connect "$s"; sleep 1; }
sh_() { timeout 40 "$adb" -s "$s" shell "$1" 2>&1; }
echo "=== privileged, own network, adb through the engine"
docker network create --label $L p1 >/dev/null; begin p1 --privileged --network p1 || exit 1
relay; sh_ 'id -u; su 0 id; ls -l /system/xbin/su; getprop ro.adb.secure'
timeout 10 "$adb" -s "$s" root
python3 -m http.server 9999 >/dev/null 2>&1 &
python3 -m http.server 9998 --bind 127.0.0.1 >/dev/null 2>&1 &
g=$(docker network inspect p1 --format '{{(index .IPAM.Config 0).Gateway}}'); m=$(ip -4 route get 192.0.2.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
[[ -z ${PROBE_APK:-} ]] || { timeout 60 "$adb" -s "$s" install "$PROBE_APK"; uid=$(root 'stat -c %u /data/data/com.example.lakeside'); echo "app uid $uid"; }
for who in root shell app; do for to in "127.0.0.1 5555" "$g 9999" "$g 9998" "$m 9999" "$m 22" "1.1.1.1 443" "github.com 443" "169.254.169.254 80"; do
  c="echo x | timeout 6 nc -w 3 $to >/dev/null; echo \$?"
  case $who in root) r=$(root "$c");; shell) r=$(sh_ "$c");; app) [[ -n ${uid:-} ]] || continue; r=$(timeout 20 docker exec -u "$uid:$uid" "$n" /system/bin/sh -c "$c" 2>&1);; esac
  echo "$who $to: $(tr '\n' ' ' <<<"$r")"; done; done
sh_ 'dumpsys package com.example.lakeside | grep -A8 "install permissions"; settings get global captive_portal_mode; ip rule | head -4'
echo "=== the question for a stranger's key"
root 'pm disable com.android.systemui/.usb.UsbDebuggingActivity; pm disable com.android.systemui/.usb.UsbDebuggingSecondaryUserActivity; input keyevent 3'
mkdir -p "$work/other"; HOME=$work/other ANDROID_USER_HOME=$work/other timeout 15 "$adb" -L "localfilesystem:$work/o.sock" connect "$s"; sleep 3
HOME=$work/other timeout 5 "$adb" -L "localfilesystem:$work/o.sock" -s "$s" shell id; HOME=$work/other timeout 5 "$adb" -L "localfilesystem:$work/o.sock" kill-server
root 'dumpsys window | grep mCurrentFocus; logcat -d | grep -iE "UsbDebugging|AdbDebuggingManager" | tail -5'
root 'getprop ro.product.cpu.abilist; getprop ro.build.version.sdk; getprop ro.build.flavor'
from=$EPOCHREALTIME; for _ in 1 2 3; do timeout 20 "$adb" -s "$s" exec-out screencap -p > "$work/a.png"; done; python3 -c "print('a picture', round(($EPOCHREALTIME - $from)/3, 2), 's')"
from=$EPOCHREALTIME; root 'reboot -p' ; sleep 1; docker inspect -f 'after reboot -p: {{.State.Status}}' "$n"; docker rm -f -v p1 >/dev/null
echo "=== without --privileged"
major=$(awk '$2 == "binder" { print $1 }' /proc/devices)
base=(--cap-add ALL --security-opt seccomp=unconfined --security-opt apparmor=unconfined --security-opt systempaths=unconfined --network none --device /dev/fuse --device /dev/kmsg)
LIMIT=40 begin n1 "${base[@]}" --device-cgroup-rule 'a *:* rwm' && echo OK-all-devices
LIMIT=40 begin n2 "${base[@]}" --device-cgroup-rule "c $major:* rwm" --cgroupns private -v /sys/fs/cgroup:/sys/fs/cgroup:rw && echo OK-cgroup-rw
LIMIT=40 begin n3 "${base[@]}" --device-cgroup-rule "c $major:* rwm" --cgroupns private --tmpfs /sys/fs/cgroup --tmpfs /dev:rw,dev,mode=755 && echo OK-tmpfs-dev
exit 0
