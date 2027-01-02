---
name: preview
description: Build and launch SwiftUI in Tether in Codex Cloud, or check numeric layout bounds and folding behavior for a Tether browser simulator. Use when the user names Tether Preview, asks to launch on Tether, or follows up on an existing Tether preview.
---

# Preview in Tether

For Tether viewport sizes, hinge behavior or control geometry, use the
[layout check](references/layout.md). A numeric check alone needs no project,
compiler, desktop or device. Do not use the layout service to open a preview.

For an app preview, use the current Cloud computer and the user's real app. Default to **iPhone Duo**
unless they choose **iPhone** or **iPad**. Tether's own compiler builds the app and loads each saved
edit into it while it runs, so the user keeps their place. Use it unless the user asks for the
environment's built-in compiler or Tether's cannot be installed here.

## Choose the source

When asked to build a new app or game and launch on Tether, implement it in SwiftUI first, with one
`@main` App in one Swift file or one folder. For an existing app, identify the target from the
project and use that target's own source folder, without tests and other targets. Ask which target
only when there are several plausible apps. Set `app` to the absolute path of that file or folder.
Never replace the app with a sample or an HTML imitation. Reuse a working preview of the same app.

## Set up Tether

Use the [setup helper](scripts/prepare.py) in **this installed skill**. When the
skill is only available through a provider, [load its files](references/hosted.md)
on the Cloud computer first. Explain the first build before running it.
The helper fetches the public ldakhoa/tether source from GitHub at commit
`75b57851549fb933f10626a26067a4a2605aebe1`, verifies the revision and runs `make web-preview`
with locked dependencies from npm. It needs Git,
Make, Python 3.10+, Node.js 22.18+ and pnpm or npm. If pnpm is absent it uses npm to
run pnpm 10.33.0. Then it installs the compiler: Swift and its WebAssembly SDK from swift.org,
checked against Swift's signing keys and a checksum, and SwiftUIWeb from GitHub at a fixed commit.
These services see ordinary download requests. Never send the user's app to them.
Respect the computer's network settings and permissions.

Use a fresh private writable cache outside the app for this Cloud task.
Reuse the same absolute cache path in additional terminals.
Set `skill` to the skill directory.

```sh
umask 077
cache=$(mktemp -d) || exit 1
export XDG_CACHE_HOME="$cache" XDG_DATA_HOME="$cache/data"
printf 'Preview cache for this session: %s\n' "$cache" >&2
preview=$(python3 -I "$skill/scripts/prepare.py") || exit 1
printf '%s\n' "$preview"
```

## Compile and follow the app

Set `port` to a free loopback port outside the configured HTTP preview ports, `name` to the app name
and `device` to `iphone-duo`, `iphone` or `ipad`. Run this in a separate long-lived terminal with
the same cache variables, and leave it running for as long as the user works on the app.

```sh
exec python3 -I "$skill/scripts/prepare.py" --cached-only --watch "$app" \
  --runner-port "$port" --name "$name" --device "$device" --browser
```

The first run installs Swift and builds the SwiftUI runtime. Allow 15 minutes and do not stop it
early. It is ready when it prints a Tether URL, which is a loopback viewer for your own checks.
Then read the 64-character build ID. It stays the same while this command runs, also after edits.

```sh
build=$(python3 -I -c 'import json, sys, urllib.request as u
print(json.load(u.urlopen(f"http://127.0.0.1:{sys.argv[1]}/changes", timeout=30))["build"])' "$port")
```

If the source does not compile, fix the Swift files and run the command again. If it stops
for another reason, such as a failed download, run it once more with the same cache: it goes on from
what is already there. If the compiler still cannot be installed or started, tell the user why and [use the built-in compiler](references/built-in-compiler.md). Say that each edit then
needs a new build and starts the app again. Never work around a blocked host.

## Choose the viewer address

The commands below open more viewers of the app that the compiler follows. `--follow` is what loads
the edits, so keep it in each of them. Prefer an owner-only HTTP preview for **Tether**, separate
from the compiler's port, which stays on loopback.
Use `--browser` so the signed-in browser runs the app inside Tether's device
frame. Taps and animation stay in the tab. Use loopback for a Desktop or
local-only request, recording, 3D folding, review handoff, local agent access
or when no suitable portal is available. Never change access settings.

1. Follow Cloud runtime's service preview checks. Get fresh `environment_status`.
   Choose a free, configured owner-only HTTP port (prefer 3000). Leave occupied
   ports alone. Use a second port or test locally.
   If no portal qualifies, skip steps 2–3 and use the loopback variant below.
2. With umask 077, write a new private JSON file outside the project at
   `status`. Copy `environment_id`, `observations_current`, any `portals_error`
   and a `portals` array containing only the matching HTTP entry verbatim.
   Set `preview_port` to its port. Never invent a URL or renew stale data.
3. Within 30 seconds run this one-off command, then remove the status file
   from another terminal once the server prints its URL or fails.

```sh
exec python3 -I "$preview" --browser --follow --swift-port "$port" --build-id "$build" \
  --name "$name" --device "$device" --port "$preview_port" --portal-status "$status"
```

For Desktop, start Live on a free loopback port. Only Live needs Playwright and Chromium.
Without them, use the loopback viewer that the compiler opened. Add `--agent` only for
requested local agent access or `--reviews` with a fresh private directory
for review handoff. Keep the terminal ID, viewer port and build ID.

```sh
exec python3 -I "$preview" --live --follow --swift-port "$port" --build-id "$build" \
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
- Keep notices available under **Info**. SwiftUIWeb, an independent implementation of part of
  SwiftUI, draws the app in WebAssembly. Say what is missing or looks different. Swift packages,
  more than one target and network access are not supported. Native builds and signing need Xcode.

## Change the app

Edit the same Swift files and assets and save them. Do not build again, restart anything or send a
new link: open viewers load the edit within seconds, and the app keeps its screen and state.
Read the compiler's terminal after each edit.

- **Updated the running app** means that the edit is in. Check it in a viewer. If the line says that
  the app was opened again, tell the user that its state started over.
- A compiler error leaves the app as it was, and the viewer shows the first error. Fix the source
  and save again.
- If the compiler's terminal has ended, for example after the computer slept, run its command again
  with the same cache, read the build ID again and restart the viewers. This takes seconds, because
  the runtime is already built.

For a requested layout check, keep this preview running and follow the
[measurement instructions](references/layout.md). A normal preview needs
no layout tool, no agent socket and no external geometry request.
