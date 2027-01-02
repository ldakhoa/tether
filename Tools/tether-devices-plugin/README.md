# Tether devices

This plugin teaches Claude to work with phones and tablets through
[Tether](https://tethercli.space/), an open-source app for the Mac. With Tether, Claude can read the
screen of an iOS simulator, an Android emulator or a real iPhone, iPad or Android device, tap and
type on it, launch your app, and read its logs and crash reports. You watch the same screen and can
take over at any time.

## What you need

- An Apple silicon Mac with macOS 26 or later.
- Tether, which you install yourself. The plugin does not contain it.
- Xcode for iOS simulators, or the Android SDK for Android emulators.

## Set up

1. Install Tether from its [releases page](https://github.com/ldakhoa/tether/releases/latest), or with
   Homebrew: `brew install --cask ldakhoa/tether/tether`.
2. Open Tether and turn on **Enable MCP Server** in **Settings ▸ Agents**.
3. Click **Connect** next to Claude Code there, then start a new Claude Code session.

Claude can walk you through these steps. Then ask for something on a device, such as "Open Settings
on the booted iPhone simulator and turn on Reduce Motion."

## What it contains and what it does

The plugin is one skill, written in plain text. It has no MCP server, hook or script, and by itself it
downloads and sends nothing. The skill asks Claude to:

- check whether Tether is installed and connected, and tell you what is missing;
- ask you before it installs Tether or changes Claude Code's configuration;
- read the guide that your copy of Tether carries, so that it matches your version.

Once Tether is connected, what its tools read from a device, such as the screen or the logs, goes to
Claude as the tools' answers. Tether sends no usage data to its developers.

The source is at [github.com/ldakhoa/tether](https://github.com/ldakhoa/tether), under GPL-3.0.
