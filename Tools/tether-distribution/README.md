# Install the standalone Tether host

The package runs on Apple silicon with macOS 26 or later. It includes the CLI, daemon, MCP helper,
the simulator camera library and browser assets, so the host can run without `Tether.app`. iOS
simulators still use Xcode on the host. Network capture is built in; paired browsers are offered it
only when the host is started with `tether serve --browser-network-capture`.

Install it from the `ldakhoa/tether` Homebrew tap and start the host:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

If Homebrew asks for tap trust, run `brew trust --formula ldakhoa/tether/tether` after tapping.

With Node.js, `npx @ldakhoa1/tether` starts the same server. Pass a command to use the CLI or
customize the server.

```sh
npx @ldakhoa1/tether
npx @ldakhoa1/tether serve --demo
```

Open the pairing link printed by the server. To connect from another computer or phone on the
same network, start the host with `tether serve --network` or `npx @ldakhoa1/tether serve --network`
and open the printed HTTPS link there. See the
[standalone browser setup](../../Packages/TetherDaemon/README.md#browser-ui) for details.

## Fleet client only

From the repository root, `make package-fleet-cli` builds a native archive for Linux or macOS.
It contains only `bin/tether-fleet`, the license and Rust notices. It does not include the
standalone Mac host, hub, browser or WebAssembly. See [the client guide](../../docs/fleet-cli.md).

## The fleet hub's image

`hub/Dockerfile` builds a container image of the fleet hub, `tether-hub`, with the browser page
it serves, for Linux servers. [docs/fleet.md](../../docs/fleet.md#in-a-container) says how to
build and run it. There is no published image yet.

## Prepare a release

From a clean checkout of the release revision, run `make check` and build the native tools and
browser client with `make standalone`. Host the matching source at the release tag. The archive
includes the packaged Rust dependencies' notices and the JS bundle's licenses.

Pass the final HTTPS download directory to the packaging script.

```sh
Tools/tether-distribution/package.sh https://downloads.example.com/tether
```

The script uses the version reported by `tether --version` and writes two files under
`build/release/browser-cli/`.

- `ldakhoa1-tether-<version>.tgz` is the npm package and the archive referenced by Homebrew.
- `Formula/tether.rb` pins the download URL and SHA-256 checksum for the tap.

The script creates local files. A release needs the archive at the generated formula's URL,
the formula in the tap, and the archive published under `@ldakhoa1/tether` in the npm registry.

The Mac app and the `tether` command share one version number, so one GitHub release carries both:
attach the archive to the Mac app's release, tagged `v<version>`, alongside the disk image and the
signed `appcast.xml`, and pass that release's download directory to the packaging script. Keep that
release as GitHub's latest so Sparkle can still fetch its appcast. Releases up to 0.2.1 kept the
archive under tags of its own (`cli-v0.2.1`).

Verify the downloaded package with `brew test tether` and `npx @ldakhoa1/tether serve --demo` on a
clean Apple silicon Mac. Check that the pairing link opens and that a second device can connect
with `--network`.
