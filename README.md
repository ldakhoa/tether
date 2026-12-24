<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether's app icon: a white goat peeking over the edge of a blue drawing sheet">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  Mirror and control iOS and Android devices from your Mac or browser.<br>
  Watch your coding agent test your app on the same device. Take over when it needs you.
</p>

<p align="center">
  English · <a href="README.zh-CN.md">简体中文</a> · <a href="README.ja.md">日本語</a>
</p>

<p align="center">
  <a href="https://github.com/ldakhoa/tether/releases/latest"><b>Download</b></a> ·
  <a href="https://tethercli.space/live/?tour=1&amp;theme=dark&amp;appearance=light"><b>Try the interactive tour</b></a> ·
  <a href="#tether-fleet">Tether Fleet</a> ·
  <a href="https://tethercli.space/">tethercli.space</a>
</p>

<p align="center">
  <a href="https://tethercli.space/?play=1#film">
    <img src="https://tethercli.space/assets/tether-one-take-finale.webp" width="100%" alt="Watch the Tether demo (1:20)"><br>
    <b>▶ Watch the Tether demo (1:20)</b>
  </a>
</p>

<p align="center">
  The tour uses simulated devices and the Lakeside sample app.
</p>

## Install

On an **Apple silicon Mac running macOS 26 or later**, [download Tether](https://github.com/ldakhoa/tether/releases/latest) and drag it to Applications, or use Homebrew.

```sh
brew install --cask ldakhoa/tether/tether
```

Open Tether and select a simulator, emulator or connected device in the sidebar. You can click, swipe and type directly in the mirror.

For a remote Mac or CI, [run the CLI, MCP server and browser UI without the Mac app](docs/standalone.md).

## Why Tether

Ask your agent to reproduce a checkout bug. Watch each tap in the mirror and follow the tool calls in the Agent tab. If the app asks for Face ID, the agent can pause while you sign in.

![An agent signs in to Lakeside on an iPhone simulator while Tether shows each tool call beside the screen](App/Screenshots/agent-sign-in.webp)

<a name="built-for-coding-agents"></a>

- **You stay in charge.** By default, Tether asks before an agent deletes a simulator or installs an app.
- **Mark up the screen.** Pin a note to a button and send your agent the screenshot with the exact element highlighted.
- **Debug beside the mirror.** Inspect requests, logs and crashes as you reproduce a problem.
- **Test different layouts.** Change text size, fold an iPhone Duo simulator or inspect a view in 3D.
- **Repeat a test.** Use the `tether` CLI to build your app, tap by label and save a screenshot in CI.
- **Check a remote build.** Control devices on a cloud Mac from your browser without rebuilding the app locally.

<details open>
<summary>How fast is a confirmed tap?</summary>

Median time over 20 warm taps on an iPhone 17 simulator. Each measurement includes checking that the app responded. [See the test setup, Android results and agent timings](docs/benchmarks.md).

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/TapTiming/tap-times-light.svg">
  <img src="Tools/TapTiming/tap-times-dark.svg" width="900" alt="Tether MCP median tap times by identifier, element reference and coordinates were 162.5, 227.9 and 215.9 ms respectively.">
</picture>

</details>

## Tether Fleet

Share the iOS simulators and Android emulators on your team’s Macs. Open a build in your browser for review, or let Fleet find the next available device for a coding agent or CI job.

[![Fleet dashboard showing available and busy devices grouped by Mac](https://tethercli.space/fleet/devices-dark.webp)](https://fleet-demo.tethercli.space/)

**[Try the Fleet demo](https://fleet-demo.tethercli.space/)** · [How Fleet works](https://tethercli.space/fleet/) · [Fleet docs](https://tethercli.space/fleet/docs/)

The demo uses sample data and needs no sign-in. To host your own fleet, [set up a hub](docs/team-simulators.md) and [connect agents and CI](docs/fleet-agents.md).

## Connecting an agent

Tether’s MCP server offers over 150 tools on the `main` branch. Your agent can read the screen, tap by label, wait for a view and check the network requests that follow.

1. In **Settings ▸ Agents**, turn on **Enable MCP Server**.
2. Click **Connect** next to Claude Code, Codex, Cursor or another supported client.
3. Launch your app in a simulator and try this prompt.

> Use Tether to read the current screen on this simulator. Tell me which buttons are available and take a screenshot. Don’t tap anything yet.

<details>
<summary>Manual MCP setup</summary>

With the server enabled, run the command for your client.

```sh
claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
codex mcp add tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
```

For other MCP clients, add this entry to your configuration.

```json
{
  "mcpServers": {
    "tether": { "command": "/Applications/Tether.app/Contents/MacOS/tether-mcp", "args": [] }
  }
}
```

</details>

The first time an agent types on a simulator, Tether turns off AutoFill Passwords and Passkeys there. You can re-enable it in **Settings ▸ General ▸ AutoFill & Passwords** on the simulator.

## What works where

Across all four device types, you can mirror the screen, take screenshots, build and run apps with Xcode or Gradle, and review crash reports.

| Device | What you can try |
| --- | --- |
| **iOS simulator** | Simulate a failed Face ID scan, send a push notification, feed a video to the camera or inspect a web view. |
| **iPhone / iPad** | Test two-finger gestures over USB or Wi-Fi, inspect accessibility elements or capture requests through a proxy. Unlock it from the Mac, a browser or the command line, with a passcode saved on the Mac with or without Touch ID. |
| **Android emulator** | Save a snapshot before checkout, slow down the network, simulate an incoming call, then restore the snapshot to try again. |
| **Android device** | Change app permissions, follow live logs, inspect files in a debuggable app or follow a foldable as it switches screens. |

[See the full device comparison, including setup requirements and limitations](docs/devices.md)

<details>
<summary>Set up Apple and Android devices</summary>

- **Apple** — Install Xcode for simulators, builds and the optional UI test runner. For a real iPhone or iPad, pair it with your Mac, enable Developer Mode, unlock it and choose **Set Up Control…** in Tether.
- **Android** — Install Android SDK Platform-Tools. Authorize USB debugging on a real device, or install the emulator and a system image.

Live logs are available on iOS simulators and Android, but not yet on real iPhones or iPads.

</details>

## Guides

- [All guides](docs/README.md) · [YAML test flows](docs/flows.md) · [Fleet CLI](docs/fleet-cli.md)
- [Agent skill](Core/crates/tether-cli/skill/tether) · [MCP tool reference](Core/crates/tether-cli/skill/tether/reference.md)
- [CLI and scripting](docs/cli.md) · [Standalone CLI and browser UI](docs/standalone.md)
- [View and web inspection](docs/inspecting.md) · [URLSession metrics](Packages/TetherNetworkMetrics/README.md)
- [Remote control from a browser or iPhone](docs/remote.md) · [Architecture](docs/architecture.md)
- [Screenshots](App/Screenshots) · [Contributing](CONTRIBUTING.md)

## Building from source

Install Xcode, [Tuist](https://tuist.dev), [rustup](https://rustup.rs), Node.js 22.18+ and npm. From the repository root, use the [pinned Rust toolchain](rust-toolchain.toml) and run the following commands.

```sh
rustup toolchain install --no-self-update
rustup target add aarch64-apple-darwin aarch64-apple-ios aarch64-apple-ios-sim wasm32-unknown-unknown
make setup
make run
```

If the browser build needs a matching `wasm-bindgen-cli`, the script prints the install command. Use `make standalone` for the CLI and browser without the Mac app.

## License and acknowledgements

Tether is free and open source under the [GPL-3.0](LICENSE).

Tether adapts simulator input techniques from [idb](https://github.com/facebook/idb) ([MIT](Packages/TetherSimulator/NOTICE)).

Other projects Tether uses include
[Sparkle](https://sparkle-project.org), [UniFFI](https://github.com/mozilla/uniffi-rs),
[rmcp](https://github.com/modelcontextprotocol/rust-sdk) and [LookinServer](https://github.com/QMUI/LookinServer).
