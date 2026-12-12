# The `tether` command

`tether` runs the tools Tether gives an agent from a shell, a script or CI. It talks to the Mac app,
or to the [standalone host](standalone.md) on a Mac without it. Install it from Settings ▸ Agents
in the app, or with Homebrew or npm as the standalone guide says.

## A sample of the commands

```sh
tether devices
tether elements --refs                        # the screen as text with @eN element refs
tether tap @e2 --settle                       # tap and wait for the UI to settle with a diff
tether wait-for "Welcome" --within 20
tether screenshot -o shot.png
tether record start --index                   # record with a frame/input timeline sidecar
tether record changes movie.mp4               # inspect recordings offline (frame, diff, changes)
tether buffer start --seconds 15              # opt-in rolling frame history
tether permissions grant notifications com.example.app
tether camera placeholder                     # animated test pattern, mirror mode, or movie capture
tether ca-debug color-blended on              # Core Animation debug overlays & memory warnings
tether add-media photo.png                    # import photos/videos into Photos or Android's gallery
tether fold half-open                         # an iPhone Duo simulator
tether device-settings set appearance dark    # appearance, text size, accessibility options
tether location set 51.5007 -0.1246           # or play a route, then clear
tether status-bar clean                       # 9:41 and full bars, for screenshots
tether push com.example.app --title Hello     # a push notification on a simulator
tether defaults com.example.app               # what the app saved in UserDefaults
tether emulator duplicate "Pixel 9" "Clean"   # copy, edit or wipe a stopped emulator
tether snapshots save "Signed in"             # a running emulator's state, to load back later
tether audit --largest-text                   # accessibility problems on this screen
tether views tree --depth 4                   # live UIKit views of apps with LookinServer
tether logs --level error --last 60
tether network requests --status error        # recorded HTTP and HTTPS traffic
tether build-run MyApp.xcodeproj --scheme MyApp
tether simulator run -- ./ui-tests.sh         # a temporary simulator for one job
tether headless --device-set /tmp/sims        # no window; approvals in the terminal
tether serve --demo                           # standalone daemon without Tether.app
tether remote browser                         # a link and a code for remote control in a browser
```

## Every tool, and what an exit status means

Every tool has a command of its own, and `tether <command> --help` shows an example. `tether tools`
lists the tools, `tether tools <tool>` shows one with its arguments and `tether call <tool>
key=value …` runs any of them by name. Exit statuses tell a failed tool (1) from Tether not running
(3), from a person declining an approval (4) and from nobody being there to approve (7), so a
script can stop instead of retrying.

## Approvals in a terminal

Without the app, a `tether` command typed in a terminal asks its approvals there when nobody
watches the daemon (a detached or auto-started one): the same question as the app's sheet,
answered on the keyboard, never by piped input or by the tool's arguments. Run with no terminal,
as an agent's subprocess or a script, it is refused with exit status 7, and so is an agent
connected to the daemon over MCP; `request_user` works the same way. Actions that erase data are
asked every time and never pre-approved.

## From another machine

Run `tether tunnel` on the Mac to use those tools from another machine. The tunnel prints an HTTPS
URL and a bearer token. On the client, set `TETHER_AUTH_TOKEN` and run `tether connect <url>` to save
the address. `tether disconnect` clears it. The tunnel runs in the foreground and requires Tether's
MCP server to be on. It uses `cloudflared` by default, or accepts `--public-origin` for an existing
reverse proxy.

## For agents

The agent skill and a reference of every tool's arguments are in
[`Core/crates/tether-cli/skill/tether`](../Core/crates/tether-cli/skill/tether).
