#!/bin/bash
# Write the Homebrew cask for the Mac app, Casks/tether.rb, into a clone of the tap.
#
#   Tools/tether-distribution/update-cask.sh <version> <disk image> <tap clone>
#
# <disk image> is the Tether-<version>.dmg that Scripts/release-mac.sh made and that the release
# tagged v<version> carries; the cask pins its SHA-256. The script only writes the file: review it,
# commit it in the tap and push it after the release is published.
set -euo pipefail

usage() {
    echo 'usage: Tools/tether-distribution/update-cask.sh <version> <disk image> <tap clone>'
}

if [[ "${1:-}" == --help ]]; then usage; exit 0; fi
if (( $# != 3 )); then usage >&2; exit 64; fi
version="$1"
dmg="$2"
tap="${3%/}"

if [[ ! "$version" =~ ^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$ ]]; then
    echo "Expected a release version such as 0.4.1, got: $version" >&2
    exit 64
fi
if [[ "$(basename "$dmg")" != "Tether-$version.dmg" ]]; then
    echo "Expected the disk image Tether-$version.dmg, got: $dmg" >&2
    exit 64
fi
if [[ ! -s "$dmg" ]]; then
    echo "Missing $dmg. Run Scripts/release-mac.sh first." >&2
    exit 1
fi
if [[ ! -f "$tap/Formula/tether.rb" ]]; then
    echo "$tap is not a clone of the tap (it has no Formula/tether.rb)." >&2
    exit 1
fi

digest="$(shasum -a 256 "$dmg" | cut -d ' ' -f 1)"
mkdir -p "$tap/Casks"
stage="$(mktemp "$tap/Casks/.tether.rb.XXXXXX")"
trap 'rm -f "$stage"' EXIT

# The app updates itself with Sparkle, so the cask says auto_updates. It links no command: the
# tap's formula puts the standalone `tether` in Homebrew's bin folder, and the app links its own
# copy from ~/.local/bin when asked (Settings > Agents > Command-Line Tool), so the two can be
# installed together. The zap paths are the release identity's folders (TetherIdentity in
# TetherCore, AppIdentity in tether-core).
cat > "$stage" <<CASK
cask "tether" do
  version "$version"
  sha256 "$digest"

  url "https://github.com/ldakhoa/tether/releases/download/v#{version}/Tether-#{version}.dmg"
  name "Tether"
  desc "Mirror and control simulators, emulators and devices, for you and coding agents"
  homepage "https://github.com/ldakhoa/tether"

  livecheck do
    url :url
    strategy :github_latest
  end

  auto_updates true
  depends_on arch: :arm64
  depends_on macos: :tahoe

  app "Tether.app"

  zap trash: [
    "~/Library/Application Support/dev.tether.Tether",
    "~/Library/Application Support/Tether",
    "~/Library/Caches/dev.tether.Tether",
    "~/Library/HTTPStorages/dev.tether.Tether",
    "~/Library/Logs/Tether",
    "~/Library/Preferences/dev.tether.Tether.plist",
    "~/Library/Saved Application State/dev.tether.Tether.savedState",
  ]

  caveats <<~EOS
    The app carries its own \`tether\` command. To put it on your PATH, open Tether and use
    Settings > Agents > Command-Line Tool, which links it from ~/.local/bin. The \`tether\`
    formula in this tap installs the same command without the app.
  EOS
end
CASK

chmod 644 "$stage"
mv "$stage" "$tap/Casks/tether.rb"
trap - EXIT
printf 'Homebrew cask for Tether %s at %s/Casks/tether.rb\n' "$version" "$tap"
