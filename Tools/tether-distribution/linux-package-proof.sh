#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/../.."
version=$(Tools/tether-distribution/version.sh)
out=build/fleet-release
name="tether-$version-linux.tar.gz"

# Verify the archive without the image's environment, especially TETHER_HUB_WEB_ROOT.
docker run --rm --network none --user 1000:1000 -e HOME=/tmp -w /tmp \
  -v "$PWD/$out:/dist:ro" debian:13-slim bash -euc '
    (cd /dist && sha256sum -c "$1.sha256")
    tar -xzf "/dist/$1"
    [[ $(bin/tether-fleet --version) == "tether-fleet $2" ]]
    grep -q "musl libc" x64/FLEET-NOTICES.txt
    grep -q "musl libc" arm64/FLEET-NOTICES.txt
    bin/tether-hub serve &
    pid=$!
    trap "kill $pid" EXIT
    for attempt in {1..30}; do
      if bin/tether-hub health >/dev/null 2>&1; then break; fi
      kill -0 "$pid"
      sleep 1
    done
    bin/tether-hub health
    exec 3<>/dev/tcp/127.0.0.1/48640
    printf "GET /dashboard/ui.js HTTP/1.1\r\nHost: localhost:48640\r\nConnection: close\r\n\r\n" >&3
    read -r status <&3
    [[ $status == "HTTP/1.1 200 "* ]]
  ' bash "$name" "$version"
