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
docker network create --label $L p1 >/dev/null; begin p1 --privileged --network p1 || exit 1
relay; timeout 60 "$adb" -s "$s" install "$PROBE_APK"
A=com.example.lakeside
echo "=== network"
root 'ip addr show; ip rule; ip route show table all | head -30; getprop | grep -iE "dns|net\.|redroid"'
root 'dumpsys connectivity | head -60'
root 'dumpsys ethernet | head -30; settings get global captive_portal_mode; ls -l /system/bin/run-as'
uid=$(root "stat -c %u /data/data/$A"); echo "app $uid"
for to in "1.1.1.1 443" "github.com 443"; do
  echo "root $to"; root "nc -w 4 $to </dev/null; echo \$?"
  echo "shell $to"; sh_ "nc -w 4 $to </dev/null; echo \$?"
  echo "run-as over adb $to"; sh_ "run-as $A sh -c 'id; nc -w 4 $to </dev/null; echo \$?'"
  echo "exec uid $to"; docker exec -u "$uid:$uid" "$n" /system/bin/nc -w 4 $to </dev/null; echo $?
done
root "nc -z -w 4 1.1.1.1 443; echo z \$?"
echo "run-as in exec"; docker exec -u 2000 "$n" /system/bin/run-as $A id
g=$(docker network inspect p1 --format '{{(index .IPAM.Config 0).Gateway}}')
root "dumpsys netpolicy | head -20; dumpsys netd 2>/dev/null | grep -iE 'uid|perm' | head -20; dumpsys connectivity trafficcontroller | head -60"
echo "=== touch"
sh_ "am start -n $A/.MainActivity"; sleep 3
f() { root 'dumpsys window | grep mCurrentFocus; dumpsys window displays | grep -m2 -E "mCurrentRotation|init="'; }
root 'wm size; dumpsys window windows | grep -E "Window #|mFrame" | head -20; dumpsys statusbar | head -30'
for c in "input swipe 324 0 324 1600 400" "input swipe 324 5 324 1600 400" "input swipe 324 30 324 1600 300" "cmd statusbar expand-notifications"; do echo "--- $c"; f; sh_ "$c"; sleep 2; f; sh_ 'input keyevent 3'; sleep 1; done
exit 0
