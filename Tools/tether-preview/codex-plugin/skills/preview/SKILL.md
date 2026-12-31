---
name: preview
description: Build and launch SwiftUI in Tether in Codex Cloud, or check numeric layout bounds and folding behavior for a Tether browser simulator. Use when the user names Tether Preview, asks to launch on Tether, or follows up on an existing Tether preview.
---

# Preview in Tether

For Tether viewport sizes, hinge behavior or control geometry, use the
[layout check](references/layout.md). A numeric check alone needs no project,
compiler, desktop or device. Do not use the layout service to open a preview.

For an app preview, use the current Cloud computer and the user's real app. Default to **iPhone Duo**
unless they choose **iPhone** or **iPad**. Keep the SwiftUI runner on loopback.
Keep the original preview running until its replacement works.

## Compile the app

1. When asked to build a new app or game and launch on Tether, implement it
   in SwiftUI first. For an existing app, identify the target from the project. Use the same Swift files as the
   Xcode target, excluding tests and other targets. Ask which target only when
   there are several plausible apps. Reuse an unchanged working preview.
2. Use the current **iPhone and iPad apps and games** skill from Cloud Environment
   and its runner instructions. Check this computer's capabilities. Follow that
   skill to build the target and start its verified runner with a free loopback
   port outside the configured HTTP preview ports. Omit portal options.
   Keep its terminal, port and 64-character build ID.
   For edits, use a new runner while the previous version is still visible.
3. If that skill, the compiler or the build is unavailable, give the specific
   reason. Keep the user's sources. Never fetch or recreate the compiler, replace
   the app with a sample, or treat an HTML imitation as a successful preview.

## Start Tether

Use the [setup helper](scripts/prepare.py) in **this installed skill**. When the
skill is only available through a provider, [load its files](references/hosted.md)
on the Cloud computer first. Explain the first build before running it.
The helper fetches the public ldakhoa/tether source from GitHub at commit
`e1adf480323188246080583ada3d65e60a24c353`, verifies the revision and the
included browser mode patch, applies the patch and runs `make web-preview`
with locked dependencies from npm. It needs Git,
Make, Node.js 22.18+ and pnpm or npm. If pnpm is absent it uses npm to
run pnpm 10.33.0. These services see ordinary package download requests.
Never send the user's app to them. Respect the computer's network settings
and permissions. If setup is blocked, report the missing access or tool.

Use a fresh private writable cache outside the app for this Cloud task.
Reuse the same absolute cache path in additional terminals and for edits.

Use Python 3.10+ on this computer. Only Tether Live needs Playwright and Chromium.
Set `skill` to the skill directory, `port` and `build` to the runner's values,
`name` to the app name, and `device` to `iphone-duo`, `iphone` or `ipad`.
Prepare Tether before checking the portal. Keep the printed executable path
for a separate long-lived terminal.

```sh
umask 077
cache=$(mktemp -d) || exit 1
export XDG_CACHE_HOME="$cache" XDG_DATA_HOME="$cache/data"
printf 'Preview cache for this session: %s\n' "$cache" >&2
preview=$(python3 -I "$skill/scripts/prepare.py") || exit 1
printf '%s\n' "$preview"
```

## Choose the viewer address

Prefer an owner-only HTTP preview for **Tether**, separate from the runner.
Use `--browser` so the signed-in browser runs the app inside Tether's device
frame. Taps and animation stay in the tab. Use loopback for a Desktop or
local-only request, recording, 3D folding, review handoff, local agent access
or when no suitable portal is available. Never change access settings.

1. Follow Cloud runtime's service preview checks. Get fresh `environment_status`.
   Choose a free, configured owner-only HTTP port (prefer 3000). For edits,
   leave occupied ports alone. Use a second port or test locally.
   If no portal qualifies, skip steps 2–3 and use the loopback variant below.
2. With umask 077, write a new private JSON file outside the project at
   `status`. Copy `environment_id`, `observations_current`, any `portals_error`
   and a `portals` array containing only the matching HTTP entry verbatim.
   Set `preview_port` to its port. Never invent a URL or renew stale data.
3. Within 30 seconds run this one-off command, then remove the status file
   from another terminal once the server prints its URL or fails.

```sh
exec python3 -I "$preview" --browser --swift-port "$port" --build-id "$build" \
  --name "$name" --device "$device" --port "$preview_port" --portal-status "$status"
```

For Desktop, start Live on a free loopback port. Add `--agent` only for
requested local agent access or `--reviews` with a fresh private directory
for review handoff. Keep the terminal ID, viewer port and build ID.

```sh
exec python3 -I "$preview" --live --swift-port "$port" --build-id "$build" \
  --name "$name" --device "$device"
```

## Show the result

- Open Tether's root on the viewer port. Check the device frame, sidebar and
  inspector. Allow two minutes for the app. Try a reversible action and check
  the resulting state. On Duo choose **Fold**, then **Unfold**. In Live use
  **Partially Open**, **Closed**, then **Open** on the bottom toolbar.
  Verify the same app state survives.
- Recheck portal access before linking. Stop the hosted listener if access
  changes. After wake, check again before relaunching. For a current owner-only
  portal, lead with **Open in Tether** using the exact HTTPS URL from status.
  Use the chat’s Web preview output to open it beside the conversation when
  available. Verify the device actually shows the app and responds to a tap.
  Link its unmodified `/licenses.txt`. Verify the hosted app when possible.
  If only loopback worked, label the link unverified.
  If access was denied, lead with Desktop instead. A new tab starts a fresh session.
- For loopback or denied access, use **Cloud Desktop** to open the viewer at
  `http://127.0.0.1:<viewer-port>/` in shared Chrome. Leave Tether in front.
  Tell the user **Desktop → Take over** and how to select the Tether tab.
  Never bypass sign-in or certificate errors. If Desktop is unavailable,
  report the limitation. Never offer the runner URL as the viewer.
- Keep notices available under **Info** and follow the compiler skill's source
  delivery guidance. This SwiftUI subset runs in WebAssembly. Native builds
  and signing need Xcode.

For a requested layout check, keep this preview running and follow the
[measurement instructions](references/layout.md). A normal preview needs
no layout tool, no agent socket and no external geometry request.
