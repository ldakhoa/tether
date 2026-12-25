#!/usr/bin/env bash
# What this distribution is, and what the doctor makes of it. Changes nothing.
root=$(cd "$(dirname "$0")/../../.." && pwd)
say() { echo "--- $*"; "$@" 2>&1 | head -n "${LINES_MAX:-20}"; }
say cat /proc/sys/kernel/osrelease
say cat /proc/version
say ps -p 1 -o comm=,args=
say ls -l /dev/kvm
say cat /etc/wsl.conf
say free -m
say nproc
say systemctl is-system-running
say systemctl --failed --no-legend --plain
say systemctl --user is-system-running
say ls -ld /run/systemd/system "/run/user/$(id -u)"
say findmnt --noheadings --output TARGET,FSTYPE,OPTIONS --target /mnt/c
say findmnt --noheadings --output TARGET,FSTYPE,OPTIONS --target "$HOME"
say sh -c 'env | grep ^WSL | cut -d= -f1'
echo '--- modes on a Windows drive'
probe=$(mktemp /mnt/c/Users/Public/fleet-probe.XXXXXX 2>&1) && {
  chmod 600 "$probe"
  stat -c '%a %U' "$probe"
  setfattr -n user.fleet -v 1 "$probe" 2>&1
  python3 -c 'import os,sys; os.setxattr(sys.argv[1], "user.fleet", b"1"); print("extended attributes work")' "$probe" 2>&1 | tail -n 1
  rm -f "$probe"
}
LINES_MAX=60
export ANDROID_HOME=${ANDROID_HOME:-$HOME/android-sdk}
say "$root/built/tether-fleet" doctor android --serve
say "$root/built/tether-fleet" doctor service
exit 0
