# Tether Preview for Claude Code

Try the SwiftUI app you are working on inside Tether, from a Claude Code cloud session and without a
Mac. Claude compiles your Swift source for the browser and gives you a private page where you can
tap, type, rotate, and fold an iPhone Duo.

## Set up once

1. On [claude.ai/customize/plugins](https://claude.ai/customize/plugins), choose **Add > Add
   marketplace** and enter `ldakhoa/tether`. Then open **tether-preview** and select **Add**. New
   cloud sessions have it from then on.
2. In the settings of your [cloud environment](https://code.claude.com/docs/en/cloud-environments),
   add `download.swift.org` to **Allowed domains**, and keep **Allow package managers** on. Swift's
   compiler comes from there.

In Claude Code in a terminal on Linux, install it with:

```sh
claude plugin install tether-preview --marketplace ldakhoa/tether
```

## Use it

Start a cloud session on the repository with your app and say what you want to see:

> Preview my app in Tether on iPhone Duo.

Claude links to an Artifact when the app works. It is private until you share it. Ask for a change in
the same session, and the same link shows the new version. The first preview takes several minutes,
because Claude sets up the compiler and builds the app twice.

## What it runs and downloads

- A shallow clone of [Tether](https://github.com/ldakhoa/tether) at this plugin's version, or from
  `main` until that version has been released.
- The Swift toolchain, checked against Swift's signing keys, the Swift WebAssembly SDK and
  [SwiftUIWeb](https://github.com/iamcgn/swiftui-web), each pinned to a version, and packages from
  the npm registry.
- Your source is compiled in the session. Only the page that Claude publishes for you leaves it.
  Tether sends no usage data to its developers.

The page draws your app with an independent implementation of part of SwiftUI. It is not Apple's
simulator: [the guide](https://github.com/ldakhoa/tether/blob/main/Tools/tether-preview/swiftui/README.md#limits)
lists the limits. To drive real devices and simulators from a Mac, use the **tether** plugin instead.
