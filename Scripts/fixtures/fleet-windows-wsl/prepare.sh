#!/usr/bin/env bash
# Run as root in a new Ubuntu 24.04 distribution of WSL 2: the account a person makes when they first
# open it, and the packages an Android emulator and its SDK need.
set -euo pipefail

account=$1
useradd --create-home --shell /bin/bash --groups sudo,kvm "$account"
# A person types their password; this check cannot.
echo "$account ALL=(ALL) NOPASSWD:ALL" > "/etc/sudoers.d/$account"
chmod 0440 "/etc/sudoers.d/$account"

export DEBIAN_FRONTEND=noninteractive
apt-get update -qq
apt-get install -y -qq --no-install-recommends attr ca-certificates curl unzip jq zip python3 \
  libatomic1 openjdk-17-jre-headless > /tmp/apt.log 2>&1 || { tail -n 30 /tmp/apt.log; exit 1; }
# The Node.js the check runs with, built elsewhere: libatomic1 above is for it.
"$(dirname "$0")/../../../built/node" --version
loginctl enable-linger "$account"
# Where the logs go, there also when a step before the check fails.
install -d -o "$account" -g "$account" "/home/$account/out"
grep -q '^\[user\]' /etc/wsl.conf || printf '\n[user]\ndefault=%s\n' "$account" >> /etc/wsl.conf
