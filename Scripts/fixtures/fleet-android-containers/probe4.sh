#!/usr/bin/env bash
set -uo pipefail
image=$PROBE_IMAGE; work=$(mktemp -d); export HOME=$work ANDROID_USER_HOME=$work/.android ADB_SERVER_SOCKET=localfilesystem:$work/adb.sock ADB_MDNS=0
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
A=com.example.lakeside
snap() { { sudo -n sysctl -a 2>/dev/null | grep -vE 'random|fs\.(inode|dentry|file|quota|aio)|ns_last_pid|net\.|sched_domain|cpu_byt|perf_cpu|numa_bal'; sudo -n find /sys -xdev \( -type f -o -type d \) -not -path '/sys/devices/virtual/*' -not -path '/sys/fs/cgroup/*' -printf '%m %U:%G %p\n' 2>/dev/null; sudo -n find /sys/kernel/tracing -maxdepth 2 -printf '%m %U:%G %p\n'; cat /proc/mounts | grep -vE 'docker|overlay'; } | sort > "$1"; }
look() {
  echo "--- open to all outside of tracing"; root "find /proc/sys /sys /proc/sysrq-trigger -type f -perm -0002 2>/dev/null | grep -v /sys/kernel/tracing" | head -60
  echo "--- tracing"; root 'find /sys/kernel/tracing -perm -0002 2>/dev/null | wc -l; ls -ld /sys/kernel /sys/kernel/tracing /sys/kernel/debug; ls /sys/kernel | head -40'
  echo "--- setuid"; root 'find /system /system_ext /vendor /product /odm /apex -xdev -type f \( -perm -4000 -o -perm -2000 \) -exec ls -l {} \; 2>/dev/null'
  echo "--- devices"; root 'find /dev \( -type c -o -type b \) -perm -0002 | tr "\n" " "'
  relay; timeout 60 "$adb" -s "$s" install "$PROBE_APK" | tail -1; sh_ "am start -n $A/.MainActivity" >/dev/null; sleep 4
  echo "--- app"; sh_ "run-as $A sh -c 'id -u; nc -z -w 4 github.com 443 </dev/null && echo net; for f in \$(find /dev -type b 2>/dev/null) /dev/mem /dev/port /dev/kvm /proc/kcore /dev/kmsg; do if [ -r \$f ] || [ -w \$f ]; then echo OPEN \$f; fi; done; cat /sys/kernel/tracing/tracing_on; echo p:x do_sys_open >> /sys/kernel/tracing/kprobe_events && echo KPROBE'"
  sh_ 'dumpsys window | grep mCurrentFocus; screencap -p | wc -c'
  root 'getprop | grep -E "init.svc.*(restarting|stopped)" | head -20; logcat -d -b crash | head -20; dmesg | grep -iE "bpf|tracefs" | tail -5'
}
differ() { echo "=== the machine, changed by $1"; diff "$work/before" "$work/after" | grep '^[<>]' | awk '{print}' > "$work/d"; wc -l < "$work/d"; grep -v /sys/kernel/tracing "$work/d" | head -90; grep /sys/kernel/tracing "$work/d" | head -6; }
snap "$work/before"
echo "=== /sys/kernel hidden"
docker network create --label $L p1 >/dev/null; docker network create --label $L p2 >/dev/null
if LIMIT=60 begin p1 --privileged --network p1 --tmpfs /sys/kernel:ro,size=4k,mode=755; then look; fi
snap "$work/after"; differ "a container without /sys/kernel"; docker rm -f -v p1 >/dev/null
snap "$work/before"
echo "=== as now"
begin p2 --privileged --network p2 && look
snap "$work/after"; differ "a container as now"
exit 0
