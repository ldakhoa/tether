<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether's app icon: a white goat peeking over the edge of a blue drawing sheet">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  The all-in-one device app for your Mac and your browser.<br>
  Mirror and control iPhones, iPads, Android devices, simulators and emulators.<br>
  Claude Code, Codex and Cursor test on the same screen through MCP, and you can take over at any time.<br>
  With Tether Fleet, your Macs become a self-hosted device farm for the whole team.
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

You need an **Apple silicon Mac with macOS 26 or later**. [Download Tether](https://github.com/ldakhoa/tether/releases/latest) and drag it to Applications, or use Homebrew.

```sh
brew install --cask ldakhoa/tether/tether
```

Open Tether and select a simulator, emulator or connected device in the sidebar. Click, swipe and type directly in the mirror.

To use only the browser page, install the command-line tools. They need no Mac app, so they also suit a remote Mac or CI. [More about Tether without the Mac app](docs/standalone.md)

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## Smooth on your Mac and in your browser

![Tether's browser page with an iPhone Duo simulator open on Lakeside, the device list on the left and the device's settings on the right](App/Screenshots/browser-dark.webp)

Tether mirrors at up to 60 frames per second, in the Mac app and in the browser. Open the pairing link from `tether serve`, then tap, drag, type, record and debug from the page. Put up to nine devices on one canvas.

- **Quick to answer.** A tap on a still iPhone simulator screen shows its result on the page in **28 ms**. Around version 0.7.0 it took 44 ms.
- **Even motion.** On a 60 Hz display, the Mac app now loses 0.2 of every 1,200 frames. Up to version 0.7.0 it lost 21.
- **True color.** In Chrome, the browser page shows sRGB and Display P3 colors within one level of 255. Display P3 needs a screen that can show it.

The tap time is a median, in Chrome on the same Mac as the simulator. The frame count comes from played-back frames, with no device connected. [See how each figure was measured](docs/benchmarks.md#the-live-mirror)

## Tether Fleet

**Turn your team's Macs into a shared device lab.** Fleet is a self-hosted device farm. It puts the simulators and emulators on all your Macs on one page. Teammates open them in a browser. Coding agents and CI jobs get the next free one. Start with a single Mac. Fleet is in beta.

[![Fleet dashboard showing available and busy devices grouped by Mac](https://tethercli.space/fleet/devices-dark.webp)](https://fleet-demo.tethercli.space/)

**[Try the Fleet demo](https://fleet-demo.tethercli.space/)** · [How Fleet works](https://tethercli.space/fleet/) · [Fleet docs](https://tethercli.space/fleet/docs/)

The demo uses sample data and needs no sign-in.

- **Review a build without a Mac.** Upload it once. A teammate opens it on a simulator in their browser and leaves comments on the build.
- **Give a cloud agent an iPhone.** An agent on Linux can tap through your app on an iOS simulator that runs on your Mac.
- **Let tests wait their turn.** When every matching device is busy, a CI job can wait in line and start when one is free.
- **See why a test failed.** Each run lists its steps and the check that failed. It can also keep a video.

[![A Fleet run report for the Lakeside sample app: the tap on Reserve failed because the app showed Booking failed](https://tethercli.space/fleet/runs-dark.webp)](https://fleet-demo.tethercli.space/)

### Borrow a device by name

Run `tether lend` once on a Mac. Anyone you give access can then ask for a device.

```sh
tether borrow "iPhone 17 Pro"
tether return
```

If none is free, a Mac with room makes one. If every Mac is full, you wait in line. A device made for you is deleted when you return it, and `tether lend` never lends the simulators you already have.

To share simulators you already have, run `tether join` and pick them from a list.

`join`, `lend`, `borrow` and `return` come with the first release after 0.8.0. Until then, [build Tether from source](#building-from-source) to use them. [More about lending and borrowing](docs/fleet-lend-and-borrow.md) and [joining a fleet](docs/fleet-macs.md#join-with-one-command)

Fleet uses a Mac for iOS simulators by default. Agents can also use an [experimental single-use iPhone worker](docs/fleet-disposable-workers.md#experimental-single-use-iphone-worker) with a separately installed launcher. Android emulators can also run on [a Linux machine](docs/fleet-disposable-workers.md#workers-on-a-linux-machine). To host your own fleet, [set up a hub](docs/team-simulators.md) and [connect agents and CI](docs/fleet-agents.md).

## Slim simulators

A simulator runs many background services that your app may never use. Tether starts iPhone and iPad simulators on iOS 18.5 or later without the optional ones, so each one takes almost 40% less memory. In our runs on a 24 GB Mac, twice as many fit.

<picture>
  <source media="(prefers-color-scheme: light)" srcset="Tools/SimulatorCapacity/slim-light.svg">
  <img src="Tools/SimulatorCapacity/slim-dark.svg" width="900" alt="iPhone 17 simulators running before macOS warned about memory. iOS 26.3: 2 full or 4 slim. iOS 27.0: 1 full or 2 slim.">
</picture>

One run of each on a 24 GB Mac. Each block is one simulator, as wide as the median memory it added.

Push notifications, StoreKit, widgets, share sheets, dictation and UI tests keep working. Siri, iCloud, HealthKit and HomeKit are off, and so are others such as Apple Account sign-in, Spotlight, WeatherKit, calls and Watch connectivity. If something your app needs is missing, choose **Restart as Full Simulator** on the Info tab. Tether remembers the choice for that simulator.

Slim is on by default. You can turn it off in **Settings ▸ Simulators**. [See the test setup and memory figures](docs/benchmarks.md#slim-simulators)

## Built for coding agents

Ask your agent to reproduce a checkout bug. Watch each tap in the mirror and follow the tool calls in the Agent tab. If the app asks for Face ID, the agent can pause while you sign in.

![An agent signs in to Lakeside on an iPhone simulator while Tether shows each tool call beside the screen](App/Screenshots/agent-sign-in.webp)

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

## Connecting an agent

Tether’s MCP server offers over 150 tools. Your agent can read the screen, tap by label, wait for a view and check the network requests that follow.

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

Install Xcode, [Tuist](https://tuist.dev), [rustup](https://rustup.rs), Node.js 22.18+ and [pnpm](https://pnpm.io/installation). From the repository root, use the [pinned Rust toolchain](rust-toolchain.toml) and run the following commands.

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
