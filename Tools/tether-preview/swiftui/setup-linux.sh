#!/bin/bash
# Installs what build.py needs on Linux: the pinned Swift toolchain, whose archive is
# checked against Swift's signing keys, and the two npm packages from package-lock.json.
# build.py fetches the WebAssembly SDK and the SwiftUI implementation itself, also pinned.
#
#   Tools/tether-preview/swiftui/setup-linux.sh
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
version="$(sed -n 's/^SWIFT_VERSION = "\(.*\)"$/\1/p' "$here/build.py")"
[ "$(uname -s)" = Linux ] || { echo "setup-linux.sh is for Linux" >&2; exit 1; }
for tool in curl gpg git python3 npm; do
    command -v "$tool" >/dev/null || { echo "error: install $tool first" >&2; exit 1; }
done

home="${TETHER_SWIFT_HOME:-$HOME/.local/share/tether/swift-$version}"
export PATH="$home/usr/bin:$PATH"
if ! swift --version 2>/dev/null | grep -qF "Swift version $version "; then
    # shellcheck disable=SC1091
    platform="$(. /etc/os-release && echo "$ID${VERSION_ID:-}")"
    case "$platform" in
        ubuntu24.04) gcc=13 ;;
        debian13) gcc=14 ;;
        *)
            echo "error: this script knows Ubuntu 24.04 and Debian 13, and this is $platform. Install Swift $version from swift.org, then run it again." >&2
            exit 1 ;;
    esac
    packages=(binutils libc6-dev libcurl4-openssl-dev "libgcc-$gcc-dev" libncurses-dev libpython3-dev
        libsqlite3-0 "libstdc++-$gcc-dev" libxml2-dev libz3-dev pkg-config tzdata zlib1g-dev)
    as_root=()
    [ "$(id -u)" = 0 ] || as_root=(sudo)
    # A sudo that would ask for a password only helps when someone is there to type it.
    if [ "$(id -u)" = 0 ] || sudo -n true 2>/dev/null || { [ -t 0 ] && command -v sudo >/dev/null; }; then
        ${as_root[@]+"${as_root[@]}"} apt-get update -qq || echo "warning: some package lists were not updated" >&2
        ${as_root[@]+"${as_root[@]}"} apt-get install -y -qq --no-install-recommends "${packages[@]}"
    else
        # Some cloud sessions run without root. Most of these are for Swift's debugger, so go on.
        echo "warning: no root here, so these could not be checked or installed: ${packages[*]}" >&2
    fi
    [ "$(uname -m)" = x86_64 ] || platform="$platform-$(uname -m)"
    archive="swift-$version-RELEASE-$platform.tar.gz"
    url="https://download.swift.org/swift-$version-release/${platform/./}/swift-$version-RELEASE/$archive"
    mkdir -p "$(dirname "$home")"
    work="$(mktemp -d "$home.XXXXXX")"
    trap 'rm -rf "$work"' EXIT
    curl -fsSL --retry 3 -o "$work/$archive" "$url" || {
        echo "error: could not download $url. If the network is restricted, allow download.swift.org." >&2
        exit 1
    }
    curl -fsSL --retry 3 -o "$work/$archive.sig" "$url.sig"
    # The server can send the keys compressed whether or not the client asked for that.
    curl -fsSL --retry 3 -o "$work/keys" https://www.swift.org/keys/all-keys.asc
    if gzip -t "$work/keys" 2>/dev/null; then gzip -dc "$work/keys"; else cat "$work/keys"; fi >"$work/keys.asc"
    mkdir -m 700 "$work/gnupg"
    gpg --homedir "$work/gnupg" --quiet --import "$work/keys.asc"
    gpg --homedir "$work/gnupg" --verify "$work/$archive.sig" "$work/$archive"
    mkdir "$work/swift"
    tar -xzf "$work/$archive" -C "$work/swift" --strip-components 1
    rm -rf "$home"
    mv "$work/swift" "$home"
    hash -r
fi
swift --version
npm ci --ignore-scripts --prefix "$here"
echo "Ready. In a new shell, run: export PATH=\"$(dirname "$(command -v swift)"):\$PATH\""
