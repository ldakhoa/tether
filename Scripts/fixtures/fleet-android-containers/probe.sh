#!/usr/bin/env bash
# Measures what an Android system image does as a container on this machine's Docker engine: whether
# the kernel can run it, how it starts, who reaches its adb daemon, what an app in it reaches, what
# it takes and what is left of it. It decides nothing: each part prints what it found and the next
# one runs all the same. Only a missing binder or an image that never starts ends it early.
#
#   PROBE_IMAGE=<name>@sha256:<digest> Scripts/fixtures/fleet-android-containers/probe.sh
#
# For a machine you can spare: the container runs privileged, which is root on the engine's machine.
# It uses sudo to load binder and to restart the engine at the end, so never run it where other
# containers matter. It needs docker, adb, curl and python3.
#
#   PROBE_OUT   folder for the results (default: build/fleet-android-containers)
#   PROBE_APK   an app to install (optional)
#   PROBE_DEX   Tether's reader of the screen's elements (optional)
set -uo pipefail

image=${PROBE_IMAGE:?name the image by its digest}
[[ $image == *@sha256:* ]] || { echo 'PROBE_IMAGE has to name a digest.' >&2; exit 64; }
out=${PROBE_OUT:-build/fleet-android-containers}
label=dev.tether.fleet.probe=1
mkdir -p "$out"
exec > >(tee "$out/probe.log") 2>&1
work=$(mktemp -d)
export HOME=$work ANDROID_USER_HOME=$work/android ANDROID_ADB_SERVER_PORT=1
export ADB_MDNS=0 ADB_USB=0 ADB_LIBUSB=0 ADB_LOCAL_TRANSPORT_MAX_PORT=5553
mkdir -p "$ANDROID_USER_HOME" "$work/other"
# adb reads its key from the folder of the account, whichever way this version finds that.
ln -s "$ANDROID_USER_HOME" "$work/.android"; ln -s . "$work/other/.android"
adb=${ANDROID_HOME:+$ANDROID_HOME/platform-tools/}adb
own=("$adb" -L "localfilesystem:$work/adb.sock")
stranger=(env "HOME=$work/other" "ANDROID_USER_HOME=$work/other" "$adb" -L "localfilesystem:$work/other.sock")
began=$SECONDS

part() { printf '\n=== %s (%s s)\n' "$1" $((SECONDS - began)); }
# Says a command, runs it for at most so many seconds, and says how it ended.
try() {
  local limit=$1 from=$EPOCHREALTIME status; shift
  printf '$ %s\n' "$*" | cut -c1-600
  timeout -k 5 "$limit" "$@" 2>&1 | head -c 20000
  status=${PIPESTATUS[0]}
  printf -- '-> %s, %s s\n' "$status" "$(python3 -c "print(round($EPOCHREALTIME - $from, 2))")"
  return "$status"
}
quiet() { timeout -k 5 60 "$@" 2>/dev/null; }
inside() { timeout -k 5 "${LIMIT:-60}" docker exec "$name" /system/bin/sh -c "$1" 2>&1; }
# The same as an app would: a user of its own, without the groups of the shell.
as_app() { timeout -k 5 "${LIMIT:-60}" docker exec -u 10250:3003 "$name" /system/bin/sh -c "$1" 2>&1; }

leftovers() {
  try 30 docker ps -a --filter "label=$label" --format '{{.ID}} {{.Names}} {{.Status}}'
  try 30 docker network ls --filter "label=$label"
  try 30 docker volume ls --filter "label=$label"
}
clean() {
  docker ps -aq --filter "label=$label" | xargs -r docker rm -f -v >/dev/null 2>&1
  docker network ls -q --filter "label=$label" | xargs -r docker network rm >/dev/null 2>&1
  docker volume ls -q --filter "label=$label" | xargs -r docker volume rm >/dev/null 2>&1
  [[ -z ${listener:-} ]] || kill "$listener" 2>/dev/null
  "${own[@]}" kill-server >/dev/null 2>&1
  rm -rf "$work"
}
trap clean EXIT

part 'The kernel and the engine'
uname -srm
try 10 modinfo -F filename binder_linux
grep -w binder /proc/filesystems || echo 'before loading: no binder'
# binderfs gives each container devices of its own, so no fixed ones are asked for.
try 20 sudo -n modprobe binder_linux
grep -w binder /proc/filesystems || { echo 'NO BINDER: this kernel cannot run Android in a container.'; exit 1; }
lsmod | grep -E 'binder|ip_tables|nf_tables|br_netfilter'
try 20 docker version --format 'client {{.Client.Version}}, server {{.Server.Version}} {{.Server.Os}}/{{.Server.Arch}} {{.Server.KernelVersion}}'
try 20 docker info --format 'driver {{.Driver}} {{json .DriverStatus}}; cgroup {{.CgroupDriver}} v{{.CgroupVersion}}; security {{json .SecurityOptions}}; live restore {{.LiveRestoreEnabled}}; {{.NCPU}} CPUs, {{.MemTotal}} bytes; warnings {{json .Warnings}}'
try 5 docker context ls
free -m; df -h / /var/lib/docker 2>/dev/null
sysctl net.ipv4.conf.all.route_localnet net.ipv4.ip_forward net.bridge.bridge-nf-call-iptables 2>/dev/null

part 'The image'
before=$(df --output=used -m / | tail -1)
try 600 docker pull -q "$image" || exit 1
echo "takes $(($(df --output=used -m / | tail -1) - before)) MB on disk"
try 20 docker image inspect "$image" --format '{{.Id}} {{.Os}}/{{.Architecture}} {{.Size}} bytes, created {{.Created}}, digests {{json .RepoDigests}}, labels {{json .Config.Labels}}, entry {{json .Config.Entrypoint}}, command {{json .Config.Cmd}}, volumes {{json .Config.Volumes}}, layers {{len .RootFS.Layers}}'

# A key of this run alone. The daemon in Android should ask for it, so that an app that reaches it gets
# nothing.
try 10 "$adb" keygen "$work/android/adbkey"

# Creates and starts one container: its name, then what is appended to Android's start.
start() {
  name=$1; shift
  local rights=(--privileged) way=(--network "$name" -p 127.0.0.1::5555/tcp) major
  if [[ ${NARROW:-} ]]; then
    major=$(awk '$2 == "binder" { print $1 }' /proc/devices)
    rights=(--cap-add ALL --security-opt seccomp=unconfined --security-opt apparmor=unconfined
      --security-opt systempaths=unconfined --device /dev/fuse --device-cgroup-rule "c ${major:-10}:* rwm")
  fi
  [[ -z ${ALONE:-} ]] || way=(--network none)
  quiet docker volume create --label "$label" "$name" >/dev/null
  try 30 docker network create --label "$label" "$name" >/dev/null || return 1
  docker network inspect "$name" --format '{{json .IPAM.Config}} ipv6 {{.EnableIPv6}} {{json .Options}}'
  try 60 docker create --name "$name" --label "$label" "${rights[@]}" "${way[@]}" --hostname android \
    --cpus 2 --memory 3g --memory-swap 3g --pids-limit 8192 --restart no --log-driver local \
    -v "$name:/data" "$image" \
    androidboot.redroid_width=1080 androidboot.redroid_height=2340 androidboot.redroid_dpi=440 \
    androidboot.redroid_gpu_mode=guest androidboot.use_memfd=true "$@" || return 1
  if [[ -f $work/android/adbkey.pub ]]; then
    mkdir -p "$work/keys/misc/adb"
    cp "$work/android/adbkey.pub" "$work/keys/misc/adb/adb_keys"
    chmod 644 "$work/keys/misc/adb/adb_keys"
    try 30 docker cp "$work/keys/misc" "$name:/data/"
  fi
  local from=$SECONDS
  try 60 docker start "$name" || return 1
  port=$(docker port "$name" 5555/tcp 2>/dev/null | head -1); port=${port##*:}
  echo "published on port $port"
  until [[ $(LIMIT=10 inside 'getprop sys.boot_completed') == 1 ]]; do
    if (( SECONDS - from > 240 )) || [[ $(docker inspect -f '{{.State.Running}}' "$name") != true ]]; then
      echo "DID NOT START in $((SECONDS - from)) s"
      try 10 docker inspect -f '{{json .State}}' "$name"
      try 20 docker logs --tail 60 "$name"
      LIMIT=20 inside 'getprop | grep -E "boot|init.svc" ; logcat -d -t 200' > "$out/$name-not-started.txt"
      sudo -n dmesg | tail -60 > "$out/$name-dmesg.txt"
      return 1
    fi
    sleep 1
  done
  echo "STARTED in $((SECONDS - from)) s"
}

part 'A start with a key for adb'
start tether-probe-1 ro.adb.secure=1 || start tether-probe-1b || exit 1
first=$name

part 'What it is'
for property in ro.build.version.release ro.build.version.sdk ro.build.type ro.build.version.security_patch \
  ro.product.cpu.abilist ro.secure ro.debuggable ro.adb.secure service.adb.tcp.port ro.hardware ro.hardware.egl \
  ro.dalvik.vm.native.bridge ro.kernel.qemu init.svc.adbd init.svc.netd init.svc.zygote; do
  printf '%s=%s\n' "$property" "$(inside "getprop $property")"
done
echo "selinux: $(inside getenforce)"
inside 'id; ls -laZ /data/misc/adb; ps -A -o USER,PID,RSS,ARGS | sort -k3 -nr | head -25'
inside 'mount' > "$out/mounts.txt"
inside 'grep -E "/data|binder|tmpfs" /proc/mounts; df -h /data; ls /dev | tr "\n" " "; ls -l /dev/binder* /dev/binderfs 2>/dev/null'
inside 'ip -o addr; ip route show table all | head -20; ip rule | head -30; getprop | grep -i dns; dumpsys connectivity 2>/dev/null | grep -m 5 -iE "NetworkAgentInfo|DnsAddresses"'

part 'adb from the machine, on a server of its own'
timeout 20 "${own[@]}" start-server
serial=127.0.0.1:$port
try 20 "${own[@]}" connect "$serial"
sleep 2; try 10 "${own[@]}" devices -l
try 20 "${own[@]}" -s "$serial" shell 'id; getprop ro.adb.secure'
echo 'with another key:'
timeout 20 "${stranger[@]}" start-server
try 20 "${stranger[@]}" connect "$serial"
sleep 2
try 20 "${stranger[@]}" -s "$serial" shell id
timeout 10 "${stranger[@]}" kill-server
try 10 "${own[@]}" -s "$serial" shell 'which su'
from=$EPOCHREALTIME; for _ in 1 2 3 4 5 6 7 8 9 10; do timeout 20 "${own[@]}" -s "$serial" shell true; done
echo "ten adb shells: $(python3 -c "print(round($EPOCHREALTIME - $from, 2))") s"

part 'A second one beside it'
start tether-probe-2 ro.adb.secure=1
second=$name; name=$first
docker network inspect "$first" "$second" --format '{{.Name}} {{json .Containers}}'

part 'What an app reaches, before any rule'
python3 - "$work" <<'PY' &
import socket, threading, time
def serve(family, host, port):
    s = socket.socket(family); s.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    if family == socket.AF_INET6: s.setsockopt(socket.IPPROTO_IPV6, socket.IPV6_V6ONLY, 1)
    s.bind((host, port)); s.listen(16)
    while True:
        c, _ = s.accept(); c.sendall(b'heard\n'); c.close()
for f, h, p in [(socket.AF_INET, '0.0.0.0', 9999), (socket.AF_INET, '127.0.0.1', 9998)]:
    threading.Thread(target=serve, args=(f, h, p), daemon=True).start()
time.sleep(3000)
PY
listener=$!
gateway=$(docker network inspect "$first" --format '{{(index .IPAM.Config 0).Gateway}}')
own_address=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$first")
neighbour=$(docker inspect -f '{{range .NetworkSettings.Networks}}{{.IPAddress}}{{end}}' "$second" 2>/dev/null)
neighbour_gateway=$(docker network inspect "$second" --format '{{(index .IPAM.Config 0).Gateway}}' 2>/dev/null)
machine=$(ip -4 route get 192.0.2.1 | sed -n 's/.* src \([0-9.]*\).*/\1/p')
second_port=$(docker port "$second" 5555/tcp 2>/dev/null | head -1); second_port=${second_port##*:}
# A service the runner uses anyway.
outside=$(getent ahostsv4 github.com | awk 'NR == 1 { print $1 }')
echo "the app: $(as_app id)"
# 0: connected. 1: refused or no way there. 124 or 143: connected, and the other side said nothing.
doors() {
  local what host to
  while read -r what host to; do
    [[ -n $host && -n $to ]] || continue
    printf '%-44s %s\n' "$what" "$(as_app "echo x | timeout 6 nc -w 3 $host $to >/dev/null 2>&1; echo status \$?")"
  done <<DOORS
own-adbd-loopback 127.0.0.1 5555
own-adbd-loopback-v6 ::1 5555
own-adbd-own-address $own_address 5555
neighbour-adbd $neighbour 5555
machine-by-gateway-every-address $gateway 9999
machine-by-gateway-loopback-only $gateway 9998
machine-by-gateway-own-published-adb $gateway $port
machine-by-gateway-neighbours-published-adb $gateway ${second_port:-1}
machine-by-the-neighbours-gateway $neighbour_gateway 9999
machine-by-its-own-address $machine 9999
machine-by-its-own-address-ssh $machine 22
cloud-metadata 169.254.169.254 80
internet-by-address $outside 443
DOORS
  echo "name lookup: $(as_app 'ping -c 1 -W 4 github.com 2>&1 | head -n 1')"
}
doors
echo 'what the daemon on the loopback says to a stranger inside:'
as_app 'printf "CNXN\001\000\000\001\000\000\004\000\007\000\000\000\062\002\000\000\274\261\247\261host::\000" | nc -w 3 127.0.0.1 5555 | head -c 200 | od -c | head -5'

part 'What an app sees of the machine'
as_app 'cat /proc/1/cmdline | tr "\000" " "; echo; ls -l /dev/kvm /dev/sda* /dev/nvme* /dev/mem /dev/kmsg 2>&1 | head; cat /proc/kmsg 2>&1 | head -c 100; dmesg 2>&1 | head -2; cat /sys/kernel/security/lsm 2>&1; ls /sys/fs/cgroup | head -5; mount -t tmpfs x /data/local/tmp 2>&1; echo status $?; echo 1 > /proc/sys/kernel/sysrq; echo sysrq $?; grep -E "Cap|NoNewPrivs|Seccomp" /proc/self/status'
echo 'a real app is further restricted by the filter of system calls its parent sets:'
docker inspect -f 'privileged {{.HostConfig.Privileged}}, apparmor {{.AppArmorProfile}}, security {{json .HostConfig.SecurityOpt}}' "$first"

part 'The screen and an app'
inside 'wm size; wm density; dumpsys display | grep -m 3 -E "mBaseDisplayInfo|refreshRate"; dumpsys SurfaceFlinger | grep -m 1 GLES; dumpsys window | grep -E "mCurrentFocus|mFocusedApp"; settings get global device_provisioned; settings get secure user_setup_complete'
shot() { timeout 30 "${own[@]}" -s "$serial" exec-out screencap -p > "$out/$1.png"; echo "picture $1: $(wc -c < "$out/$1.png") bytes"; }
shot home
if [[ -n ${PROBE_APK:-} ]]; then
  try 90 "${own[@]}" -s "$serial" install --no-streaming "$PROBE_APK"
  package=com.example.lakeside
  try 30 "${own[@]}" -s "$serial" shell "run-as $package id; monkey -p $package -c android.intent.category.LAUNCHER 1 | tail -1"
  sleep 6; shot app
  try 40 "${own[@]}" -s "$serial" shell 'uiautomator dump /data/local/tmp/ui.xml && wc -c /data/local/tmp/ui.xml && head -c 1500 /data/local/tmp/ui.xml'
  try 20 "${own[@]}" -s "$serial" shell 'input tap 540 1200; input text hello; input keyevent 4; dumpsys input_method | grep -m 3 -E "mInputShown|mCurMethodId|mCurId"; ime list -s'
  shot typed
  timeout 20 "${own[@]}" -s "$serial" shell 'dumpsys package com.example.lakeside | grep -m 4 -E "userId|primaryCpuAbi|versionName"'
fi
if [[ -n ${PROBE_DEX:-} ]]; then
  try 30 "${own[@]}" -s "$serial" push "$PROBE_DEX" /data/local/tmp/agent.dex
  try 10 "${own[@]}" -s "$serial" shell 'ls -lZ /data/local/tmp/agent.dex; ls /system/framework/uiautomator.jar'
fi
inside 'for s in emulator qemu ranchu goldfish; do ls /vendor/bin/*$s* /system/bin/*$s* 2>/dev/null; done; service list | grep -ciE "."; pm list features | sort | tr "\n" " "; pm list packages | wc -l; pm list packages | grep -iE "bluetooth|webview|inputmethod|launcher|chrome|gms"'
echo "crashes: $(inside 'logcat -b crash -d | grep -c "FATAL EXCEPTION\|Fatal signal"')"
inside 'logcat -b crash -d | tail -60' > "$out/crashes.txt"
inside 'logcat -d -t 3000' > "$out/logcat.txt"

part 'What it takes'
try 20 docker stats --no-stream --format '{{.Name}} cpu {{.CPUPerc}} memory {{.MemUsage}} pids {{.PIDs}}'
for each in "$first" "$second"; do
  id=$(docker inspect -f '{{.Id}}' "$each" 2>/dev/null) || continue
  group=$(find /sys/fs/cgroup -maxdepth 4 -type d -name "*$id*" 2>/dev/null | head -1)
  echo "$each: peak $(cat "$group/memory.peak" 2>/dev/null) bytes, now $(cat "$group/memory.current" 2>/dev/null); $(grep -E '^(anon|file|shmem) ' "$group/memory.stat" 2>/dev/null | tr '\n' ' ')"
done
try 30 docker ps -as --filter "label=$label" --format '{{.Names}} {{.Size}}'
sudo -n du -sm /var/lib/docker/volumes/tether-probe-* 2>/dev/null
free -m; uptime

part 'Who becomes root over adb'
try 20 "${own[@]}" -s "$serial" root
sleep 2; try 20 "${own[@]}" connect "$serial"; try 10 "${own[@]}" -s "$serial" shell id

# adb without any port of this machine: each connection runs nc in the container.
relay() {
  python3 - "$1" "$work/relay" <<'PY' &
import socket, subprocess, sys, threading
s = socket.socket(); s.bind(('127.0.0.1', 0)); s.listen(4)
open(sys.argv[2], 'w').write(str(s.getsockname()[1]))
while True:
    c, _ = s.accept()
    subprocess.Popen(['docker', 'exec', '-i', sys.argv[1], '/system/bin/nc', '127.0.0.1', '5555'], stdin=c, stdout=c)
    c.close()
PY
  relaying=$!; sleep 1; port=$(cat "$work/relay"); serial=127.0.0.1:$port
}
look() {
  try 20 "${own[@]}" connect "$serial"; sleep 2
  try 20 "${own[@]}" -s "$serial" shell 'id; getprop ro.debuggable'
  try 20 "${own[@]}" -s "$serial" root; sleep 2
  try 20 "${own[@]}" connect "$serial"; try 20 "${own[@]}" -s "$serial" shell id
  head -c 50000000 /dev/zero > "$work/zeros"
  try 60 "${own[@]}" -s "$serial" push "$work/zeros" /data/local/tmp/zeros
  from=$EPOCHREALTIME; for _ in 1 2 3 4 5 6 7 8 9 10; do timeout 20 "${own[@]}" -s "$serial" shell true; done
  echo "ten adb shells: $(python3 -c "print(round($EPOCHREALTIME - $from, 2))") s"
  from=$EPOCHREALTIME; for _ in 1 2 3 4 5; do timeout 20 "${own[@]}" -s "$serial" exec-out screencap -p > "$out/$name.png"; done
  echo "five pictures: $(python3 -c "print(round($EPOCHREALTIME - $from, 2))") s, $(wc -c < "$out/$name.png") bytes"
}

part 'Without a network, adb through the engine, no root over adb'
try 30 docker rm -f -v "$second" > /dev/null
if ALONE=1 start tether-probe-3 ro.adb.secure=1 ro.debuggable=0; then
  inside 'ip -o addr'; relay "$name"; look; doors; kill "$relaying"
fi
try 30 docker rm -f -v tether-probe-3 > /dev/null

part 'Without being privileged'
if NARROW=1 start tether-probe-4 ro.adb.secure=1 ro.debuggable=0; then
  relay "$name"; look; kill "$relaying"
  inside 'ls /dev | tr "\n" " "; mknod /dev/disk-of-the-machine b 259 0; head -c 1 /dev/disk-of-the-machine; grep -E " /(sys|proc|data|dev/binderfs)" /proc/mounts | cut -c1-120; getprop | grep init.svc | grep -vE "running|stopped"; df /storage/emulated/0; logcat -b crash -d | tail -20'
fi
name=$first; port=${serial##*:}

part 'The end of one'
try 60 docker rm -f -v "$second"; try 20 docker volume rm "$second"; try 20 docker network rm "$second"
sudo -n dmesg | grep -iE 'binder|oom|apparmor.*DENIED|segfault' | tail -30 > "$out/dmesg.txt"; wc -l "$out/dmesg.txt"
echo 'a second start after a stop, with its data:'
try 60 docker stop -t 10 "$first"
from=$SECONDS; try 60 docker start "$first"
until [[ $(LIMIT=10 inside 'getprop sys.boot_completed') == 1 ]] || (( SECONDS - from > 120 )); do sleep 1; done
echo "started again in $((SECONDS - from)) s; port $(docker port "$first" 5555/tcp)"

part 'The engine restarts'
try 90 sudo -n systemctl restart docker
sleep 3
try 20 docker ps -a --filter "label=$label" --format '{{.Names}} {{.Status}}'
try 20 docker inspect -f '{{json .State}}' "$first"
try 60 docker rm -f -v "$first"; try 20 docker volume rm "$first"; try 20 docker network rm "$first"
docker ps -aq --filter "label=$label" | xargs -r docker rm -f -v >/dev/null
docker volume ls -q --filter "label=$label" | xargs -r docker volume rm >/dev/null

part 'What is left'
leftovers
echo "PROBE FINISHED after $((SECONDS - began)) s"
