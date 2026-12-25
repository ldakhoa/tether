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
  docker cp -q "$work/keys/misc" "$n:/data/"; local t=$SECONDS; docker start "$n" || return 1
  until [[ $(root 'getprop sys.boot_completed') == 1 ]]; do
    if (( SECONDS - t > ${LIMIT:-60} )) || [[ $(docker inspect -f '{{.State.Running}}' "$n") != true ]]; then
      echo "$n DID NOT START in $((SECONDS - t)) s: $(docker inspect -f '{{.State.Status}} {{.State.ExitCode}}' "$n")"; docker logs --tail 15 "$n"; sudo -n dmesg | grep -E ' init: ' | grep -vE 'starting service|Parsing|Service .* (is|has)|processing action' | head -40; echo; sudo -n dmesg | grep -iE 'fatal|panic|abort' | tail; return 1; fi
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
  sudo -n find /sys -xdev \( -type f -o -type d \) -not -path '/sys/devices/virtual/*' -not -path '/sys/fs/cgroup/*' -not -path '/sys/module/*' -not -path '/sys/fs/ext4/*' -printf '%m %U:%G %p\n' 2>/dev/null | sort > "$1.sys"
  sudo -n find /sys/devices/virtual /sys/kernel/tracing -maxdepth 4 -type f -printf '%m %U:%G %p\n' 2>/dev/null | sort > "$1.more"; ls -l /dev | sort > "$1.dev"; }
boot="androidboot.redroid_width=1080 androidboot.redroid_height=2340 androidboot.redroid_dpi=440 androidboot.redroid_gpu_mode=guest androidboot.use_memfd=true ro.adb.secure=1 ro.debuggable=0"
A=com.example.lakeside
docker image inspect "$image" --format '{{json .Config.Entrypoint}} {{json .Config.Cmd}} {{json .Config.Env}}'
run() { docker run --rm --privileged --entrypoint "$1" "$image" "${@:2}" 2>&1 | head -5; }
docker network create --label $L p1 >/dev/null
m='/system/bin/bootstrap/linker64 /system/bin/toybox mount'
tail_='exec "$@"'
ro='for d in $D; do [ -e $d ] || continue; '"$m"' -o bind $d $d && '"$m"' -o remount,bind,ro $d || exit 70; done; '
keep='k=/proc/sys/vm/mmap_rnd_bits; '
P='/proc/sys/kernel /proc/sys/vm /proc/sys/fs /proc/sys/dev /proc/sys/debug /proc/sysrq-trigger'
# A second mount of its own, on top of the closed folder, stays open.
rnd="$m"' -t proc proc /mnt && '"$m"' -o bind /mnt/sys/vm/mmap_rnd_bits /proc/sys/vm/mmap_rnd_bits && /system/bin/bootstrap/linker64 /system/bin/toybox umount /mnt || exit 71; '
base=(--privileged --network p1 --tmpfs /sys/kernel:ro,size=4k,mode=755)
snap "$work/a"
for way in sys proc proc+rnd all+rnd; do
  first=/system/bin/bootstrap/linker64 rest=/system/bin/sh
  case $way in sys) shut="D=/sys; $ro";; proc) shut="D='$P'; $ro";; proc+rnd) shut="D='$P'; $ro$rnd";; all+rnd) shut="D='$P /sys'; $ro$rnd";; esac; shut="$shut$tail_"; sudo -n dmesg -C
  echo "=== $way"
  if begin p1 "${base[@]}" -e LD_LIBRARY_PATH_=x --entrypoint "$first" "$image" $rest -c "$shut" sh /init qemu=1 androidboot.hardware=redroid $boot; then
    snap "$work/b"
    for k in ctl sys; do echo "== $k"; diff "$work/a.$k" "$work/b.$k" | grep '^[<>]' | grep -vE 'veth|/loop|/net/' | head -40; done
    root 'cat /proc/1/cmdline | tr "\0" " "; echo; grep -E " /(sys|proc)" /proc/mounts; [ -w /proc/sys/kernel/modprobe ] && echo OPEN; [ -w /sys/power/state ] && echo OPEN; find /sys -xdev -type f -perm -0002 | head'
    relay; timeout 60 "$adb" -s "$s" install "$PROBE_APK" | tail -1; sh_ "am start -n $A/.MainActivity" >/dev/null; sleep 4
    sh_ "run-as $A sh -c 'id -u; nc -z -w 4 github.com 443 </dev/null && echo net'; dumpsys window | grep mCurrentFocus; screencap -p | wc -c; input keyevent 3"
    root 'getprop | grep restarting; logcat -d -b crash | head -20; settings get system screen_brightness; dumpsys battery | head -5'
  fi
  docker rm -f -v p1 >/dev/null
done
exit 0
