<p align="center">
  <img src="App/Resources/Assets.xcassets/AppIcon.appiconset/icon_128x128@2x.png" width="88" height="88" alt="Tether's app icon: a white goat peeking over the edge of a blue drawing sheet">
</p>

<h1 align="center">Tether</h1>

<p align="center">
  <b>Tether for Mac</b> mirrors iOS and Android devices. Control them yourself or let a coding agent take over through MCP.<br>
  With <a href="#tether-fleet"><b>Tether Fleet</b></a>, one Mac can host an iOS and Android device lab for your whole team.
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

Invited to a fleet? [Join in your browser](docs/team-simulators.md#join-your-team). You can skip the installation.

**No Mac?** Ask Codex or Claude Code in the cloud to build a SwiftUI app or game and launch it on Tether. It runs in the browser, with no Mac, connected device, download or fleet. [More about Tether Preview](#tether-preview) · [Steps for the agent](Tools/tether-preview/swiftui/README.md#from-a-cloud-session)

Tether for Mac requires an **Apple silicon Mac with macOS 26 or later**. [Download Tether](https://github.com/ldakhoa/tether/releases/latest) and drag it to Applications, or use Homebrew.

```sh
brew install --cask ldakhoa/tether/tether
```

Open Tether and select a simulator, emulator or connected device in the sidebar. Click, swipe and type directly in the mirror.

To use only the browser page, install the command-line tools. They need no Mac app, so they also suit a remote Mac or CI. [More about Tether without the Mac app](docs/standalone.md). An early build controls private Android emulators and iOS simulators [on Linux](docs/standalone.md#on-linux).

```sh
brew tap ldakhoa/tether
brew install tether
tether serve
```

## Smooth on your Mac and in your browser

Tether mirrors your devices at up to **60 fps** in the Mac app and in your browser. Use [Canvas](docs/remote.md#the-canvas) to test the same app on up to nine devices at once.

<picture>
  <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-compact-light.webp">
  <source media="(max-width: 680px)" srcset="App/Screenshots/browser-canvas-compact-dark.webp">
  <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/browser-canvas-light.webp">
  <img src="App/Screenshots/browser-canvas-dark.webp" width="100%" alt="Lakeside on iPhone 17, Pixel 9 (Android), iPad, Apple Watch and iPhone Duo. The device list is on the left. The inspector on the right shows the Duo’s fold controls.">
</picture>

With [four demo devices](docs/benchmarks.md#in-the-app) on the canvas, the Mac app sent **60 frames per second** to macOS for display. In a [separate test](docs/benchmarks.md#the-browser-page) with Chrome and one iPhone simulator on the same Mac, the median tap response was **28 ms**.

## Tether Preview

**Build and use a SwiftUI app in your browser, without a Mac.**

Tether compiles your Swift source to WebAssembly and opens the app on an iPhone, iPad or iPhone Duo in a browser tab. With hot reload, each edit loads into the running app. Most edits keep the app on the same screen, with its state.

![Lakeside runs on an iPhone in Tether Preview. Edits to its source change the button’s color, add a control for the number of nights and show the nights on the button. The app keeps the 5 nights that were chosen.](App/Screenshots/preview-hot-reload.webp)

Three edits to the app’s source, each saved while the app runs. Recorded in real time.

- **Claude Code on the web:** [Add the plugin once](Tools/tether-preview/claude-plugin/README.md#set-up-once), then ask “Preview my app in Tether on iPhone Duo.”
- **Codex Cloud:** For hot reload, ask Codex to [set up Tether’s own compiler](Tools/tether-preview/swiftui/README.md#set-up-once) and run [`build.py watch`](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app) with `--browser`. The [Tether Preview plugin](Tools/tether-preview/README.md#with-the-tether-preview-plugin) opens your app too, but it uses Codex’s compiler, which needs a new build for each edit.
- **Your Linux computer:** [Set up the compiler](Tools/tether-preview/swiftui/README.md#set-up-once), then [watch your source](Tools/tether-preview/swiftui/README.md#see-each-edit-in-the-running-app).

An independent implementation of SwiftUI draws the app, not Apple’s, and it covers only part of the API. It compiles the Swift packages that your app uses, but not ones that are only a binary or a macro. Check your app in a simulator before you ship. [All limits](Tools/tether-preview/swiftui/README.md#limits)

## Tether Fleet

**Host your team’s device lab on a single Mac.**

That Mac runs Fleet, iOS simulators and Android emulators. Anyone you invite can pick a device in their browser and test your app, even from Windows or Linux.

**[Set up Fleet](docs/team-simulators.md#set-up-a-fleet)** · [Try a sample build](https://tethercli.space/fleet/#testing) (no sign-in)

<a href="https://tethercli.space/fleet/#how-it-works">
  <picture>
    <source media="(max-width: 680px) and (prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-compact-light.webp">
    <source media="(max-width: 680px)" srcset="App/Screenshots/fleet-host-compact-dark.webp">
    <source media="(prefers-color-scheme: light)" srcset="App/Screenshots/fleet-host-light.webp">
    <img src="App/Screenshots/fleet-host-dark.webp" width="100%" alt="One Mac hosts Fleet. A browser on Windows controls an iOS simulator while a browser on Linux controls an Android emulator at the same address.">
  </picture>
</a>

[Connect another Mac](docs/fleet-macs.md#adding-macs) to run more devices at once. Your team keeps using the same web address.

The [Device Router](https://tethercli.space/fleet/#how-it-works) finds a free device for your [coding agent](docs/fleet-agents.md) or [CI job](docs/flows.md#run-on-a-fleet). If no Mac can take the request, it waits in line.

[Tether Fleet](https://tethercli.space/fleet/) is open source, self-hosted and in beta. [Security guide](docs/fleet-security.md)

<details>
<summary>How a teammate reviews a build</summary>

[Share a build](docs/fleet-pilot.md) with a teammate. They can try it in a browser, leave a comment on that build and send you a link to the comment.

<p align="center">
  <a href="https://tethercli.space/fleet/#review-ios"><img src="App/Screenshots/fleet-review.png" width="600" alt="An iPhone simulator and the reviewer’s feedback on the same build, side by side."></a>
</p>

In [30 local trials](docs/fleet-benchmarks.md), the link opened the right comment every time. The median was **103 ms**. Both browser accounts and the Fleet hub ran on one M5 Pro Mac with 24 GB of RAM.

</details>

### Borrow a device by name

Run `tether lend` on a Mac to offer temporary devices. To lend existing simulators, run `tether join`, select them and turn on **Agents can control them**. This option is off by default. [Borrowing from another computer](docs/fleet-lend-and-borrow.md#borrow-a-device) also requires a device control token.

```sh
tether borrow "iPhone 17 Pro"
tether return
```

The [Device Router](https://tethercli.space/fleet/#how-it-works) reuses a matching device if one is free. If no match is available, a Mac running `tether lend` can create one if it has enough CPU and RAM. Otherwise, Fleet queues the request. It deletes temporary devices when you return them.

`join`, `lend`, `borrow` and `return` need Tether 0.9.0 or later. [More about lending and borrowing](docs/fleet-lend-and-borrow.md) and [joining a fleet](docs/fleet-macs.md#join-with-one-command)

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
- **Use several devices at once.** Ask your agent to log in on iOS and Android. It runs the steps on both at the same time.
- **Repeat a test.** Use the `tether` CLI to build your app, tap by label and save a screenshot in CI.
- **Check a remote build.** Control devices on a cloud Mac from your browser without rebuilding the app locally.
- **Preview SwiftUI without a Mac.** Ask Claude Code or Codex in the cloud to open your app in [Tether Preview](#tether-preview). Tap, type and fold it in a browser. With hot reload, in Claude Code or with Tether’s own compiler in Codex Cloud and on Linux, each edit loads into the running app, and the [Previews tab](Tools/tether-preview/swiftui/README.md#open-one-screen-from-its-preview) opens any `#Preview` directly and shows a screen on every display, in dark, with large text and in another language. Select a view to see [the line of code that made it](Tools/tether-preview/swiftui/README.md#find-the-code-of-a-view), or mark it on your phone and [send the note to Claude](Tools/tether-preview/swiftui/README.md#send-notes-from-a-shared-page). On GitHub, an action shows [before and after pictures on each pull request](docs/preview-pull-requests.md).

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

- **Apple** — Install Xcode for simulators, builds and the optional UI test runner. For a real iPhone or iPad, pair it with your Mac, enable Developer Mode, unlock it and choose **Set Up Control…** in the Mac app or the [standalone browser page](docs/standalone.md#real-iphones-and-ipads).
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
