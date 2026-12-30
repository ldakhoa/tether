---
name: preview
description: Open the user's SwiftUI app in Tether on the Codex Cloud desktop. Use for “preview my app in Tether”, browser simulator requests naming Tether, and follow-up builds of that preview. Use the native Tether tools for paired devices.
---

# Preview in Tether

Use the current Cloud computer and the user's real app. Default to **iPhone Duo**
unless they choose **iPhone** or **iPad**. Keep both services on loopback and
the original preview running until the new one works.

## Compile the app

1. Identify the app target from the project. Use the same Swift files as the
   Xcode target, excluding tests and other targets. Ask which target only when
   there are several plausible apps. Reuse an unchanged working preview.
2. Use the current **iPhone and iPad apps and games** skill from Cloud Environment
   and its runner instructions. Check this computer's capabilities. Follow that
   skill to build the target and start its verified runner with a free loopback
   port. Omit portal options. Keep its terminal, port and 64-character build ID.
   For edits, use a new runner while the previous version is still visible.
3. If that skill, the compiler or the build is unavailable, give the specific
   reason. Keep the user's sources. Never fetch or recreate the compiler, replace
   the app with a sample, or treat an HTML imitation as a successful preview.

## Start Tether

Use the [setup helper](scripts/prepare.py) in **this installed skill**. When the
skill is only available through a provider, [load its files](references/hosted.md)
on the Cloud computer first. The directory package carries the runtime. A source-only
installation fetches a fixed revision from the public Tether repository and runs
`make web-preview` in a private temporary checkout. It needs Git, Make, Node
22.18+ and pnpm or npm. Respect denied network access and leave settings alone.

Use a Python 3.10+ interpreter with Playwright and Chromium on this computer.
Set `skill` to the skill directory, `port` and `build` to the runner's values,
`name` to the app name, and `device` to `iphone-duo`, `iphone` or `ipad`.
Run the server in a separate long-lived terminal.

```sh
preview=$(python3 -I "$skill/scripts/prepare.py") || exit 1
exec python3 -I "$preview" --live --swift-port "$port" --build-id "$build" \
  --name "$name" --device "$device"
```

For review handoff add `--reviews` with a fresh private directory. Add `--agent`
only for requested local agent access to the selected browser simulator. Keep
the terminal ID and the printed Tether URL with this build. A failed setup
must leave other listeners and approvals alone.

## Show the result

- Use **Cloud Desktop** to open the printed Tether URL in shared Chrome beside
  this chat. The runner port is the input to Tether. Only the Tether page shows
  the simulator sidebar, inspector and bottom toolbar. Keep those controls in
  view. On a narrow display the inspector opens below the device.
- Allow up to two minutes for the app to appear. Test a safe, reversible action
  and check its result. On Duo, use **Partially Open**, **Closed**, then **Open**
  on the bottom bar. Check that the same app state returns. Leave the working
  tab in front. If Desktop is unavailable, explain what you could verify.
- Tell the user how to reach **Desktop → Take over** and what worked. A Cloud
  loopback URL only works inside that computer. Keep the runner's unmodified
  notices available under **Info** and follow the compiler skill's guidance for
  source delivery and notices. This previews a SwiftUI subset in WebAssembly.
  Native builds and signing need Xcode.
