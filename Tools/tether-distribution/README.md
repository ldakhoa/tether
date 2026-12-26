# Install the standalone Tether host

The package runs on Apple silicon with macOS 26 or later. It includes the CLI, daemon, MCP helper,
the remote Fleet client (`tether-fleet`), the simulator camera library and browser assets, so the
host can run without `Tether.app`. iOS simulators still use Xcode on the host. Network capture is
built in; paired browsers are offered it only when the host is started with
`tether serve --browser-network-capture`.

Install it from the `ldakhoa/tether` Homebrew tap and start the host:

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

If Homebrew asks for tap trust, run `brew trust --formula ldakhoa/tether/tether` after tapping.

With Node.js, `npx @tether-cli/tether` starts the same server. Pass a command to use the CLI or
customize the server, `tether-mcp` to run the stdio MCP server an agent starts, or `tether-fleet`
to run the [remote Fleet client](../../docs/fleet-cli.md).

```sh
npx @tether-cli/tether
npx @tether-cli/tether serve --demo
npx @tether-cli/tether tether-mcp
npx @tether-cli/tether tether-fleet --version
```

Open the pairing link printed by the server. To connect from another computer or phone on the
same network, start the host with `tether serve --network` or `npx @tether-cli/tether serve --network`
and open the printed HTTPS link there. See the
[standalone browser setup](../../Packages/TetherDaemon/README.md#browser-ui) for details.

## Fleet client only

The Apple silicon package above already includes `tether-fleet`. Releases after 0.8.0 can include
static Linux programs, `tether-fleet-<version>-x86_64-unknown-linux-musl.tar.gz` and
`tether-fleet-<version>-aarch64-unknown-linux-musl.tar.gz` with their `SHA256SUMS`; the
[client guide](../../docs/fleet-cli.md#install) says how to install one. For an Intel Mac, or to
build from source, `make package-fleet-cli` from the repository root builds a native archive for
Linux or macOS. Each archive contains only `bin/tether-fleet`, the license and the notices of what
is linked into it. It does not include the standalone Mac host, hub, browser or WebAssembly.

## The fleet hub's image

`hub/Dockerfile` builds a container image of the fleet hub, `tether-hub`, with the browser page
it serves, for Linux servers. [docs/fleet-hub.md](../../docs/fleet-hub.md#in-a-container) says how to
run it. For releases after 0.8.0, the maintainer can publish it for x86_64 and arm64 as
`ghcr.io/ldakhoa/tether-hub`.

## Linux programs and the hub's image

`.github/workflows/fleet-linux-programs.yml` builds both. A push, a merge and a release publish
nothing: a pull request that touches the client or this folder builds the programs, runs each one
on clean Debian and Alpine containers against a hub of the same checkout, and pushes the image to a
registry that lasts as long as the job.

To add them to a release that exists, run the workflow by hand (Actions ▸ Fleet Linux programs ▸
Run workflow) with the release's tag, such as `v0.9.0`, and tick **publish**. Without the tick it
does everything except publishing. The tag must match the version in `Core/Cargo.toml`.

- The archives and `SHA256SUMS` are added to the release. Nothing there is replaced: a file with
  the same content counts as done, and one with other content stops the upload. When an upload
  failed halfway, use **Re-run failed jobs**, which uploads the files the run already built. If the
  release holds an unfinished file, delete it there first. A repository with immutable releases
  refuses files on a published release: add them while the release is a draft.
- The image is pushed once the archives are in the release. It gets the tag `<version>`,
  `<major>.<minor>` when no release of that line is newer, and
  `latest` when no release at all is newer. Drafts and pre-releases do not count. A version that
  the registry has is never replaced; running again only completes its other tags. The two
  processor types also stay visible as `<version>-amd64` and `<version>-arm64`. For a release
  that was a draft during the run, publish it and then re-run the image job within seven days, to
  set `<major>.<minor>` and `latest`.
- The first push creates the package as private. Make it public once, in the package's settings on
  GitHub.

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

- `tether-cli-tether-<version>.tgz` is the npm package and the archive referenced by Homebrew.
- `Formula/tether.rb` pins the download URL and SHA-256 checksum for the tap.

Once the release exists, add its [Linux programs and hub image](#linux-programs-and-the-hubs-image).

The script creates local files. A release needs the archive at the generated formula's URL,
the formula in the tap, and the archive published under `@tether-cli/tether` in the npm registry.
Publishing the GitHub release publishes the archive to npm: `.github/workflows/npm.yml` downloads
it from the release and runs `npm publish` under npm's trusted publishing, which the package's
settings on npmjs.com grant to that workflow file in this repository. Run the workflow by hand with
a release tag to publish an older release's archive again. `Scripts/publish-npm.sh` publishes the
newest local archive by hand with a token of the npm account that owns the scope, read from
`NPM_TOKEN` or from the login keychain, where `Scripts/publish-npm.sh --save-token` stores it; npm
accepts a token that skips two-factor authentication only for a while longer, so prefer the
workflow.
The archive's `README.md`, the package's page on npm, is `npm-README.md` here.

The package is also listed in the MCP Registry as `io.github.ldakhoa/tether`, described by
`server.json` at the repository root. Its `version` and its package's `version` are the release's
version: change them in the commit that numbers the release. The registry accepts a version only
once npm has it, because it checks that the npm package's `package.json` names the server in
`mcpName`. After an owner has approved the version on npmjs.com, publish the entry from the
release's checkout with the registry's publisher CLI (`brew install mcp-publisher`), signing in as
the GitHub account `ldakhoa` that the `io.github.ldakhoa/` namespace belongs to:

```sh
mcp-publisher validate
mcp-publisher login github
mcp-publisher publish
```

Clients that install servers from the registry run `npx @tether-cli/tether@<version> tether-mcp`,
which `tether.sh` hands to the stdio helper `bin/tether-mcp`. The
[Claude Code plugin](../../Core/crates/tether-cli/skill/README.md) runs the same command at the
version its manifest names, because Claude's plugin directory refuses a plugin that runs `@latest`.
Once npm has the new release, set both `version` and the package version in
`Core/crates/tether-cli/skill/.claude-plugin/plugin.json` to it. Before that, a plugin that is
installed or updated would ask npm for a package it does not have.

The Mac app and the `tether` command share one version number, so one GitHub release carries both:
attach the archive to the Mac app's release, tagged `v<version>`, alongside the disk image and the
signed `appcast.xml`, and pass that release's download directory to the packaging script. Keep that
release as GitHub's latest so Sparkle can still fetch its appcast. Releases up to 0.2.1 kept the
archive under tags of its own (`cli-v0.2.1`).

The tap also has a cask for the Mac app, `Casks/tether.rb`, which pins the disk image's SHA-256.
After `Scripts/release-mac.sh`, write it into a clone of the tap (`ldakhoa/homebrew-tether`) and
commit it there with the formula:

```sh
Tools/tether-distribution/update-cask.sh <version> build/release/Tether-<version>.dmg <tap clone>
```

The cask links no command, so `brew install tether` and `brew install --cask tether` from the tap
install side by side: Homebrew's `bin` folder keeps the formula's `tether`, and the app links its
own from `~/.local/bin` when asked in Settings ▸ Agents. The app updates itself with Sparkle, so the
cask is marked `auto_updates` and `brew upgrade` skips it; an outdated cask matters only for new
installs.

Verify the downloaded package with `brew test tether` and `npx @tether-cli/tether serve --demo` on a
clean Apple silicon Mac. Check that the pairing link opens and that a second device can connect
with `--network`.
