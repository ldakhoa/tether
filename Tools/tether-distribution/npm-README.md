# Tether

Mirror and control iPhones, iPads, iOS and watchOS simulators and Android emulators from a browser
page, the `tether` command or an AI agent's MCP connection, without the Tether Mac app.

This package is Tether's standalone host: the `tether` command (including `tether hub` for
self-hosted fleets), `tether-fleet`, the MCP server, the device daemon and the browser page. It
runs on an Apple silicon Mac with macOS 26 or later. iOS simulators need Xcode on that Mac, Android
emulators the Android SDK, and real iPhones and iPads a USB cable or the same network.

## Try it

```sh
npx @tether-cli/tether serve --demo
```

starts the host with made-up devices, no Xcode or simulator needed, and prints a link to its
browser page.

## Use it

```sh
npx @tether-cli/tether serve                   # the browser page, the CLI and the MCP socket
npx @tether-cli/tether serve --network         # also over HTTPS for other computers and phones
npx @tether-cli/tether serve --device-sound    # stream simulator or emulator audio to the browser
npx @tether-cli/tether devices                 # any other tether command
npx @tether-cli/tether hub serve --join        # start a self-hosted fleet hub with this Mac joined
npx @tether-cli/tether tether-mcp              # the stdio MCP server a coding agent starts
npx @tether-cli/tether tether-fleet ...        # the client for a Tether fleet hub
```

Open the pairing link the host prints. To give the devices to a coding agent, add the MCP server
to it, for example `claude mcp add tether -- npx -y @tether-cli/tether@latest tether-mcp`; the
guide below says how for each agent. Tether is also in the MCP Registry as
`io.github.ldakhoa/tether`.

The same package installs with Homebrew as a `tether` command:

```sh
brew tap ldakhoa/tether
brew install tether
```

## More

- [Tether without the Mac app](https://github.com/ldakhoa/tether/blob/main/docs/standalone.md):
  the host, the browser page, audio, agents and real devices.
- [Share simulators with your team](https://github.com/ldakhoa/tether/blob/main/docs/team-simulators.md)
  and [How a fleet works](https://github.com/ldakhoa/tether/blob/main/docs/fleet.md).
- [Running a flow](https://github.com/ldakhoa/tether/blob/main/docs/flows.md): YAML test flows.
- [The tether command](https://github.com/ldakhoa/tether/blob/main/docs/cli.md).
- [The Mac app and everything else](https://github.com/ldakhoa/tether).

Tether is free software under the GNU General Public License v3.0.
