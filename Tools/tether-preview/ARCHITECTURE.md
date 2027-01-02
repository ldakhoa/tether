# How Tether Preview runs a SwiftUI app

The Cloud compiler turns supported Swift and SwiftUI code into a browser build.
An owner-only preview runs that build inside Tether in the user's browser.
[Live](https://tethercli.space/live/) runs it in a separate Chromium context
on the preview computer for recording, 3D folding and inspection. A native
iOS build still needs Xcode.

[Installation and walkthrough](README.md) · [Example app](Rounds.swift)

## From a Cloud chat to Tether

The [preview skill](codex-plugin/skills/preview/SKILL.md) finds the SwiftUI target
in the user's project. Tether's [own compiler](swiftui/hot/README.md) builds the
app on the Cloud computer, serves it on loopback and turns each saved edit into
code for the running app. Where that compiler cannot be installed, the skill asks
the Cloud environment's iPhone and iPad skill to compile the app, without hot reload.

- The [setup helper](codex-plugin/skills/preview/scripts/prepare.py) fetches a
  fixed Tether commit and runs `make web-preview` in a checkout in a private cache
  outside the app. It reuses that cache and checks the program's digest. With
  `--watch` it installs Swift and runs `build.py watch` from the same checkout.
- The [packager](package_codex.py) also has a `--bundled` mode for isolated
  environments. Its separate skill restores the server, browser files, model
  and notices from the ZIP. It checks each file and stops on damage.
- The skill passes the runner port and build ID to Tether. It checks for a
  separate owner-only HTTP port and links to the Tether viewer through that
  portal. The shared Cloud browser can also reach the viewer on loopback.
  Each viewer follows the same compiler, so an edit reaches all of them.
  Launching a preview does not require a layout tool call.

For an owner-only HTTP preview, Cloud forwards the public host and scheme.
Tether accepts the portal proxy only with one matching HTTPS hostname from
the current environment. Live display commands require the original browser
origin and screen token. The portal page includes its viewer script and style
with exact SHA-256 hashes so that loading the interface takes one request.
The app and its notices stay separate. Local and exported pages keep their
relative asset URLs.

## One verified build

[preview.py](preview.py) reads `/simulator` and `/licenses.txt` from the chosen
runner on loopback. It computes the runner's build ID from the two SHA-256 digests
in order and compares it with the ID from compilation. Changing either document
invalidates the pair. The server keeps the verified bytes in memory and serves the
original viewer and notices at the same origin. It serves no source directories.

## Browser mode

The owner-only link defaults to `--browser`. [Workspace](../../Packages/TetherRemote/Web/src/preview/direct.tsx)
loads the SwiftUI runner in Window mode at `/builds/<id>/window?device=window`.
That document adds a fixed stylesheet to the verified viewer. It hides the
runner's toolbar and gives the app the full area of Tether's screen. The
document has the same sandbox policy as the original. Tether keeps the app
in an opaque frame with script permission and no same-origin access.

[PreviewFrames](../../Packages/TetherRemote/Web/src/preview/PreviewFrames.tsx)
keeps the frame mounted when the user folds, rotates or zooms. Switching
between the 951 × 669 inner display and the 466 × 678 cover resizes the
same instance. The browser delivers input to the app and draws its frames.
This mode starts no capture process, issues no screen token and makes no
`/screen` requests. A new tab or a reload starts a new app instance.

The inspector includes display settings, build information, app controls,
logs and review notes. To use the Live tools below, launch a separate Live
session. Its app state is independent.

## Live mode

```mermaid
flowchart TD
    S["Rounds.swift"] --> C["Cloud SwiftUI compiler"]
    C --> R["Runner on loopback"]
    R -->|"Viewer and notices"| P["Tether Preview checks the build ID"]
    P -->|"Pinned app"| D["Isolated Chromium context per simulator"]
    P -->|"Live React app"| U["Browser beside Cloud chat"]
    U -->|"Touch, key, size"| P
    P -->|"Input and resize"| D
    D -->|"App frames and visible elements"| P
    P -->|"Display stream"| U
    U -->|"Save review"| N["Optional private JSON file"]
    A["Tether CLI or MCP client"] <-->|"Optional private socket"| P
```

The browser beside chat handles Tether's layout, input and device model. Chromium on
the Cloud computer executes the app. A phone opening a private preview only needs
a browser. A new tab starts its own app session. The Cloud desktop shows the session
already running in that desktop's browser.

The browser client and an app can each use WebAssembly for different purposes.
Tether's paired client normally uses a Rust WebAssembly module for its protocol.
This preview uses the demo's in-page protocol. The SwiftUI compiler and the app's
WebAssembly runtime are independent of that choice.

With `--follow`, which `swiftui/build.py watch` sets, the verified build is a page without an app.
[follow.py](follow.py) reads the parts of the app from the same runner, now and after each edit. In
Live mode it loads them into each open Chromium context. In browser mode the visitor's tab asks for
them at `/edits` and `/parts/<number>`, which have the same host check as the rest of the page, and
posts them to the sandboxed frame. Tether shows whether an edit compiled.
[How edits are compiled](swiftui/hot/README.md).

### Install the app on a browser simulator

[main.tsx](../../Packages/TetherRemote/Web/src/preview/main.tsx) prepares the local
host and mounts [App.tsx](../../Packages/TetherRemote/Web/src/App.tsx). The host
implements the normal browser messages for devices, streams and tools.
**New Simulator…** adds a profile to the tab. **Start** binds it to this build ID
and launches an independent screen. There is no device pairing, OS image, app
signing or installation on any physical device.

[render.py](render.py) opens the verified viewer in Window mode. Chromium reads
the original response directly from the preview's build-specific loopback URL.
This avoids copying a large SwiftUI document through the browser automation
connection. Startup allows 90 seconds for navigation and 30 for the first
display. Input keeps its shorter timeout. The renderer then measures
the app iframe and adjusts the outer viewport until the app has the exact size
of the chosen display. Only the app rectangle is captured. Tether's toolbars
stay outside that rectangle. If the viewer cannot fit, the display fails instead
of sending touches into the viewer's controls.

### Fold, tap and inspect

[The display adapter](../../Packages/TetherRemote/Web/src/preview/device.ts)
feeds JPEG frames into the ordinary mirror decoder. Each one is a screenshot that
the server takes, so it asks for fewer of them while nobody touches the app. On an
exported page the app runs in the page itself. There the adapter gets an
`ImageBitmap`, without a codec, each time the app has drawn. It sends the app's screen
and the 3D device model separately. The [shared hinge](../../Packages/TetherRemote/Web/src/demo/hinge.ts)
and shell animator drive the same bottom controls as Live.

| Toolbar position | Hinge | Upright app size |
| --- | ---: | ---: |
| Open | 180° | 951 × 669 |
| Partially Open | 130° | 951 × 669 |
| Closed | 0° | 466 × 678 |

A fold resizes the same app. It preserves SwiftUI state. When a fold from rest
changes displays, Tether finishes pending input and waits for the first frame
at the new size before turning the 3D model. This keeps a slow resize from
showing a score left over from the previous visit to that display. Mirrored input passes
through the current frame geometry into upright app coordinates. A touch from an
obsolete display revision is ignored. Screenshots are lossless PNGs of the app.
The Record button saves the mirror. To capture the conversation or toolbar,
record a separate isolated demo desktop with permission.

## The inspector

The host advertises only implemented tools. Tether's usual inspector chooses
the tabs and their order. The same panel moves below the app on narrow screens.

| Control | What it operates on |
| --- | --- |
| Device Settings | Fold sequences, hardware keys, browser color scheme, contrast and reduced motion. An app can ignore media preferences. |
| Info and Apps | Build ID, runtime, notices, quit and relaunch for this install. |
| Logs and Network | Tether session events and display request timings. No browser request bodies, app traffic interception or system logs. |
| Inspect Views and Accessibility | Visible browser labels, roles, frames, reading order, target sizes and estimated solid-color contrast. Custom drawing and native screen reader behavior require separate checks. |
| Review | A frozen app image, selected context, annotations and notes. |
| Agent | Optional local MCP connection and activity for the selected simulator. |

The browser runtime supports single-pointer input and keyboard events. Hardware
sensors, push notifications and other native services are outside this experiment.
Live uses a browser capture loop, so motion and latency can differ from a native
stream. Passing a preview check establishes browser behavior only.

## A change from review to Swift

In [Rounds](Rounds.swift), save a score, mark the rows and ask for a saved-round
total. With `--reviews`, Tether writes a private file containing the build ID, note,
app coordinates and chosen context. An agent can read that file, update the Swift
logic and launch the next verified build. Confirm that Undo both restores the
last score and removes it from the total. Save reviews before refreshing the tab.

With `--agent` a client can also ask the [private MCP peer](agent.py) for the
selected screen's elements, a screenshot, installed apps, settings and saved
reviews. It can tap and change supported settings. The peer routes each call to
one visible tab. It rejects ambiguous targets and checks that the selected app
is still running. Agent access is optional and restricted to loopback launches.

## Checking a layout

The [hosted layout server](layout-mcp/README.md) is separate from the private
MCP peer above. It cannot reach the browser or operate a device.
`get_tether_viewports` uses the same logical dimensions and hinge thresholds
as the preview. `check_tether_layout` compares supplied rectangles with the
viewport and with each other. A fixed-position prediction and measurements
after the app has rearranged its controls answer different questions.

For an observed layout, the user first enables local inspection. The
[reader](codex-plugin/skills/preview/scripts/measure.py) checks that the same
browser simulator remains selected, matches controls by role and label on the
preview computer and emits numeric bounds in a consistent order. The user can
keep those measurements local. Only with permission may the agent call the
hosted tool with those bounds. The request has no screenshot, control label,
project path or socket address. Results describe visible browser frames.
Controls outside the visible tree and native hit areas require other checks.

## Operating boundaries

- Use trusted apps on isolated computers. Each Live screen runs with a fresh browser
  context. The app retains the document sandbox. External asset requests are
  blocked. At most eight screens can be active per server. Normal tab closure
  releases its screens. On loopback the server watches up to three tabs at a
  time for abrupt disconnections. If all eight screens are in use, it can free
  the oldest disconnected screen after allowing ten seconds to reconnect.
  Other screens have the usual 30-minute idle limit.
- Each launch is pinned to one build. Restarting a simulator relaunches that
  build. Opening a new build starts a new session. The tab saves simulator
  metadata across refreshes, never the live Wasm heap.
- The default listener is on loopback. A private HTTP preview requires a fresh
  owner-only portal check. Keep the runner on loopback. Review files stay off
  HTTP. The [launch guide](README.md#open-a-private-preview-on-mobile) covers
  access checks and the one-off server lifecycle.
- `--direct` embeds the complete viewer in a smaller page without Playwright.
  It is a portability option. Use `--live` for the 3D Duo toolbar.
