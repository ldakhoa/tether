#!/bin/bash
# Package the standalone build and generate a Homebrew formula for the same archive.
set -euo pipefail

root="$(cd "$(dirname "$0")/../.." && pwd)"
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
usage() {
    echo 'usage: Tools/tether-distribution/package.sh <download directory URL> [<standalone directory>]'
}

if [[ "${1:-}" == --help ]]; then usage; exit 0; fi
if (( $# < 1 || $# > 2 )); then usage >&2; exit 64; fi
download="${1%/}"
url_pattern='^(https://[A-Za-z0-9.-]+(:[0-9]+)?(/[A-Za-z0-9/_.~%-]+)?|file:///[A-Za-z0-9/_.~%-]+)$'
if [[ ! "$download" =~ $url_pattern ]]; then
    echo 'Pass an HTTPS download directory URL, or a file URL for local testing.' >&2
    exit 64
fi
source="${2:-$root/build/standalone}"
out="$root/build/release/browser-cli"

for name in tether tether-mcp tether-fleet tether-daemon; do
    path="$source/bin/$name"
    if [[ ! -f "$path" || ! -x "$path" ]] || ! lipo -verify_arch arm64 "$path"; then
        echo "Missing Apple silicon executable $path. Run make standalone first." >&2
        exit 1
    fi
done
# The Android agent: without it emulator screens are read with uiautomator (about 2 s a read) and
# real Android devices are mirrored by screenshots.
if [[ ! -s "$source/bin/TetherAndroidAgent.dex" ]]; then
    echo "Missing $source/bin/TetherAndroidAgent.dex. Install an Android SDK and a JDK, then run make standalone." >&2
    exit 1
fi
for name in index.html THIRD-PARTY-LICENSES.txt; do
    if [[ ! -s "$source/web/$name" ]]; then
        echo "Missing $source/web/$name. Run make standalone first." >&2
        exit 1
    fi
done
if [[ ! -f "$source/driver/Driver/TetherDriver.xcodeproj/project.pbxproj" ]]; then
    echo "Missing $source/driver, the test runner's project. Run make standalone first." >&2
    exit 1
fi
serve_help="$("$source/bin/tether" help serve)"
if [[ "$serve_help" != *--web-root* ]]; then
    echo 'The standalone CLI is missing browser support. Run make standalone in the browser-enabled checkout.' >&2
    exit 1
fi

version_output="$("$source/bin/tether" --version)"
version_pattern='^tether ((0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*))$'
if [[ ! "$version_output" =~ $version_pattern ]]; then
    echo "Expected a release version in 'tether --version', got: $version_output" >&2
    exit 1
fi
version="${BASH_REMATCH[1]}"
fleet_version="$("$source/bin/tether-fleet" --version)"
if [[ "$fleet_version" != "tether-fleet $version" ]]; then
    echo "Expected 'tether-fleet $version' from tether-fleet --version, got: $fleet_version" >&2
    exit 1
fi
# npm names a scoped package's archive after the scope and name: @scope/name -> scope-name-<version>.tgz.
package_name="$(node -p "require('$root/Tools/tether-distribution/package.json').name")"
archive="$(printf '%s' "${package_name#@}" | tr '/' '-')-$version.tgz"
# The MCP Registry entry (server.json) names this package and version, and the registry checks
# that the package's mcpName names the entry.
registry_entry="$(node -p "const s = require('$root/server.json'); const p = s.packages.find((p) => p.identifier === '$package_name'); [s.name, s.version, p ? p.version : ''].join(' ')")"
mcp_name="$(node -p "require('$root/Tools/tether-distribution/package.json').mcpName")"
if [[ "$registry_entry" != "$mcp_name $version $version" ]]; then
    echo "server.json ($registry_entry) does not match this package (mcpName $mcp_name, version $version). Number the release in server.json too." >&2
    exit 1
fi

mkdir -p "$out/Formula"
stage="$(mktemp -d "$out/.package.XXXXXX")"
trap 'rm -rf "$stage"' EXIT
package="$stage/package"
mkdir "$package"
cp "$root/Tools/tether-distribution/"{package.json,tether.sh} "$root/LICENSE" \
    "$root/Packages/TetherSimulator/NOTICE" "$package/"
node "$root/Tools/tether-distribution/rust-notices.mjs" "$root/Core/Cargo.toml" > "$package/RUST-NOTICES.txt"
# The page npm shows for the package.
cp "$root/Tools/tether-distribution/npm-README.md" "$package/README.md"
chmod +x "$package/tether.sh"
cp -R "$source/bin" "$source/driver" "$source/web" "$package/"
(
    cd "$package"
    npm pkg set "version=$version"
    npm pack --quiet --pack-destination "$stage"
)
digest="$(shasum -a 256 "$stage/$archive" | cut -d ' ' -f 1)"

cat > "$stage/tether.rb" <<FORMULA
class Tether < Formula
  desc "Run Tether's standalone device host and browser UI"
  homepage "https://github.com/ldakhoa/tether"
  url "$download/$archive"
  version "$version"
  sha256 "$digest"
  license "GPL-3.0-only"

  depends_on arch: :arm64
  depends_on macos: :tahoe

  def install
    libexec.install "bin", "driver", "web"
    bin.install_symlink libexec/"bin/tether", libexec/"bin/tether-mcp", libexec/"bin/tether-fleet"
    pkgshare.install "LICENSE", "NOTICE", "RUST-NOTICES.txt"
  end

  test do
    assert_equal "tether #{version}", shell_output("#{bin}/tether --version").strip
    assert_equal "tether-fleet #{version}", shell_output("#{bin}/tether-fleet --version").strip
    assert_match "--web-root", shell_output("#{bin}/tether help serve")
    assert_path_exists libexec/"bin/TetherAndroidAgent.dex"
    assert_path_exists libexec/"web/index.html"
    assert_path_exists libexec/"web/THIRD-PARTY-LICENSES.txt"
    assert_path_exists libexec/"driver/Driver/TetherDriver.xcodeproj/project.pbxproj"
  end
end
FORMULA

mv "$stage/$archive" "$out/"
mv "$stage/tether.rb" "$out/Formula/"
printf 'Package at %s/%s\nHomebrew formula at %s/Formula/tether.rb\n' "$out" "$archive" "$out"
