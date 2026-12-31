---
name: preview
description: Build and launch SwiftUI in Tether on a Codex Cloud desktop, or check numeric layout bounds and folding behavior for a Tether browser simulator. Use when the user names Tether Preview, asks to launch on Tether, or follows up on an existing Tether preview.
---

# Preview in Tether

For Tether viewport sizes, hinge behavior or control geometry, use the
[layout check](references/layout.md). A numeric check alone needs no project,
compiler, desktop or device. Do not use the layout service to open a preview.

For an app preview, use the current Cloud computer and the user's real app. Default to **iPhone Duo**
unless they choose **iPhone** or **iPad**. Keep both services on loopback and
the original preview running until the new one works.

## Compile the app

1. When asked to build a new app or game and launch on Tether, implement it
   in SwiftUI first. For an existing app, identify the target from the project. Use the same Swift files as the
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
on the Cloud computer first. Explain the first build before running it.
The helper fetches the public ldakhoa/tether source from GitHub at commit
`1486e8d21eb1feff8e958e8bd8ab94387b2f09bd`, verifies the revision and
runs `make web-preview` with locked dependencies from npm. It needs Git,
Make, Node.js 22.18+ and pnpm or npm. If pnpm is absent it uses npm to
run pnpm 10.33.0. These services see ordinary package download requests.
Never send the user's app to them. Respect the computer's network settings
and permissions. If setup is blocked, report the missing access or tool.

Use a fresh private writable cache outside the app for this Cloud task.
Reuse the same absolute cache path in additional terminals and for edits.

Use a Python 3.10+ interpreter with Playwright and Chromium on this computer.
Set `skill` to the skill directory, `port` and `build` to the runner's values,
`name` to the app name, and `device` to `iphone-duo`, `iphone` or `ipad`.
Run the server in a separate long-lived terminal.

```sh
umask 077
cache=$(mktemp -d) || exit 1
export XDG_CACHE_HOME="$cache"
printf 'Preview cache for this session: %s\n' "$cache" >&2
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

For a requested layout check, keep this preview running and follow the
[measurement instructions](references/layout.md). A normal preview needs
no layout tool, no agent socket and no external geometry request.
