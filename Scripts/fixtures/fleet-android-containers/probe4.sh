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
  docker create --name "$n" --label $L --cpus 2 --memory 3g --memory-swap 3g --hostname android -v "$n:/data" --log-driver json-file \
    --mount type=bind,src=/dev/null,dst=/system/xbin/su "$@" >/dev/null || return 1
  docker cp -q "$work/keys/misc" "$n:/data/"; rm -rf "$work/hw"; docker cp -q "$n:/system/etc/init/hw" "$work/hw" && { grep -v 'mount pstore' "$work/hw/init.rc" > "$work/orig.rc"; cat "$work/first.rc" "$work/orig.rc" > "$work/hw/init.rc"; sed -i "/^service zygote/a\\    capabilities $caps" "$work"/hw/init.zygote*.rc; ls -l "$work/hw"; grep -A9 '^service zygote' "$work"/hw/init.zygote64.rc; docker cp -q "$work/hw" "$n:/system/etc/init/"; } || echo NO-RC; local t=$SECONDS; docker start "$n" || return 1
  until [[ $(root 'getprop sys.boot_completed') == 1 ]]; do
    if (( SECONDS - t > ${LIMIT:-60} )) || [[ $(docker inspect -f '{{.State.Running}}' "$n") != true ]]; then
      echo "$n DID NOT START in $((SECONDS - t)) s: $(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$n")"; docker logs --tail 15 "$n"; sudo -n dmesg | grep -E ' init: ' | grep -vE 'starting service|Parsing|Service .* (is|has)|processing action' | grep -vE 'property' | tail -40; echo; sudo -n dmesg | grep -iE 'fatal|panic|abort' | tail; return 1; fi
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
snap() { sudo -n sysctl -a 2>/dev/null | grep -vE 'random|fs\.(inode|dentry|file|quota|aio)|ns_last_pid|net\.|sched_domain|perf_cpu|numa_bal' | sort > "$1.ctl"
  sudo -n find /sys -xdev \( -type f -o -type d \) -not -path '/sys/devices/virtual/*' -not -path '/sys/fs/cgroup/*' -not -path '/sys/module/*/sections/*' -not -path '/sys/fs/ext4/*' -printf '%m,%U:%G\t%p\n' 2>/dev/null | sort > "$1.sys"
  sudo -n find /sys/devices/virtual /sys/kernel/tracing -maxdepth 4 -type f -printf '%m,%U:%G\t%p\n' 2>/dev/null | sort > "$1.more"; ls -l /dev | sort > "$1.dev"; }
boot="androidboot.redroid_width=1080 androidboot.redroid_height=2340 androidboot.redroid_dpi=440 androidboot.redroid_gpu_mode=guest androidboot.use_memfd=true ro.adb.secure=1 ro.debuggable=0"
A=com.example.lakeside
docker image inspect "$image" --format '{{json .Config.Entrypoint}} {{json .Config.Cmd}} {{json .Config.Env}}'
run() { docker run --rm --privileged --entrypoint "$1" "$image" "${@:2}" 2>&1 | head -5; }
docker network create --label $L p1 >/dev/null
base=(--privileged --network p1 --tmpfs /sys/kernel:ro,size=4k,mode=755)
snap "$work/a"
rule() { echo "    mount none $1 $1 bind"; echo "    mount none none $1 remount bind ro"; echo "    mount none $1 $1 bind"; }
caps="CHOWN DAC_OVERRIDE DAC_READ_SEARCH FOWNER FSETID KILL SETGID SETUID SETPCAP LINUX_IMMUTABLE NET_BIND_SERVICE NET_BROADCAST NET_ADMIN NET_RAW IPC_LOCK IPC_OWNER SYS_CHROOT SYS_PTRACE SYS_PACCT SYS_ADMIN SYS_BOOT SYS_NICE SYS_RESOURCE SYS_TTY_CONFIG MKNOD LEASE AUDIT_WRITE AUDIT_CONTROL SETFCAP MAC_OVERRIDE MAC_ADMIN SYSLOG WAKE_ALARM BLOCK_SUSPEND AUDIT_READ PERFMON BPF CHECKPOINT_RESTORE"
rest=(--network p1 --tmpfs /sys/kernel:ro,size=4k,mode=755)
open=(--security-opt apparmor=unconfined --security-opt seccomp=unconfined --security-opt systempaths=unconfined --security-opt label=disable --device-cgroup-rule 'a *:* rwm')
for way in privileged; do
  { echo "on early-init"; [ $way = privileged ] || { echo "    mount none none /sys remount bind rw"; echo "    mount none none /sys/fs/cgroup remount bind rw"; }
    for d in /proc/sys/{kernel,vm,fs,dev,debug} /proc/sysrq-trigger /sys/power /sys/module /sys/firmware; do rule $d; done
    for f in kernel/unprivileged_bpf_disabled vm/mmap_rnd_bits; do t=/dev/.${f##*/}; echo "    write $t 24"; echo "    mount none $t /proc/sys/$f bind"; done; echo; } > "$work/first.rc"
  case $way in privileged) base=(--privileged "${rest[@]}");; notime) base=(--cap-add ALL --cap-drop SYS_TIME "${open[@]}" "${rest[@]}");;
    few) base=(--cap-add ALL); for c in SYS_TIME SYS_MODULE SYS_RAWIO SYS_BOOT MAC_ADMIN MAC_OVERRIDE; do base+=(--cap-drop $c); done; base+=("${open[@]}" "${rest[@]}");; esac
  sudo -n dmesg -C; echo "=== $way"
  if begin p1 "${base[@]}" "$image" $boot; then
    snap "$work/b"; echo "== ctl"; diff "$work/a.ctl" "$work/b.ctl" | grep '^[<>]'
    echo "== sys, files there before and after"; awk -F'\t' 'NR==FNR{a[$2]=$1;next} ($2 in a)&&a[$2]!=$1{print a[$2],$1,$2}' "$work/a.sys" "$work/b.sys" | grep -v /loop | head -60
    root 'for p in 1 $(pidof zygote64 system_server ueventd); do grep -h -E "Name|CapBnd|CapPrm|CapAmb" /proc/$p/status; done; ls /dev | wc -l; ls /dev | tr "\n" " "; mount | grep -E "cgroup|binder"; getprop | grep restarting'
    relay; timeout 60 "$adb" -s "$s" install "$PROBE_APK" | tail -1; sh_ "am start -n $A/.MainActivity" >/dev/null; sleep 4
    sh_ "run-as $A sh -c 'id -u; nc -z -w 4 github.com 443 </dev/null && echo net'; dumpsys window | grep mCurrentFocus; screencap -p | wc -c; input keyevent 3"
    t0=$(date +%s); up0=$(cut -d. -f1 /proc/uptime); root "cmd alarm set-time $(( (t0+500)*1000 ))"; sleep 1; t1=$(date +%s); up1=$(cut -d. -f1 /proc/uptime)
    echo "CLOCK of the machine moved by $(( t1-t0-(up1-up0) )) s"; sudo -n date -s "@$(( t0+$(cut -d. -f1 /proc/uptime)-up0 ))" >/dev/null
    root 'logcat -d -b crash | head -20; logcat -d | grep -iE "settime|set the time|settimeofday|capset" | head; ls -A /sys/fs/pstore; cap=$(grep CapPrm /proc/$(pidof system_server)/status); cap=${cap##*[!0-9a-f]}; echo "cap $cap $(( 0x${cap#????????} & 0x2030000 ))"; ls -l /system/etc/init/hw'
  fi
  docker rm -f -v p1 >/dev/null
done; exit 0
