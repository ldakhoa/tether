# How Tether Preview runs a SwiftUI app

The Cloud SwiftUI runner compiles your Swift source to WebAssembly (Wasm). **The app runs
in the browser.** Tether puts its existing device sidebar, inspector, zoom, design
and review controls around the runner's viewer. A tap goes straight to the app. The server only needs to serve the build
and, if you opt in, save review notes.

## One build, one review, one edit

```mermaid
sequenceDiagram
    participant Agent as Coding agent
    participant Runner as Cloud SwiftUI runner
    participant Host as Tether Preview
    participant Browser as Your browser
    Agent->>Runner: Build the SwiftUI source
    Runner-->>Agent: Verified build ID
    Agent->>Runner: Serve that build on loopback
    Agent->>Host: Start with the runner port and build ID
    Host->>Runner: Read /simulator and /licenses.txt
    Runner-->>Host: Viewer with Wasm and license notices
    Host->>Host: Verify both files against the ID
    Browser->>Host: Open preview
    Host-->>Browser: Tether UI and sandboxed viewer
    opt Create an additional simulator
        Browser->>Browser: New Simulator → iPhone Duo → Start
        Browser->>Host: Check the selected build by ID
        Host-->>Browser: Same verified viewer and notices
        Browser->>Browser: Launch on the open Foldable display
    end
    Browser->>Browser: Tap a button and update Swift state
    opt Save for Agent
        Browser->>Host: Submit a marked region and comment
        Host->>Host: Write a private review file
        Agent->>Agent: Read the local file and edit Swift
        Agent->>Runner: Compile the next build
    end
```

For example, suppose the first version of a counter has **Add** and **Reset**. Mark the
counter and write “Show the last three rounds and let me undo one.” The agent can read
the saved note, edit the Swift state and views, compile a second build and open it in
Tether. Check that Undo removes the last round and the total changes by the right amount.

## Where each part runs

| Part | Responsibility |
| --- | --- |
| Cloud SwiftUI runner | Compiles a supported subset of SwiftUI. Serves one self-contained viewer with the Wasm, device picker and rotation controls, plus license notices. |
| Tether Preview on the same computer | Reads the two files over loopback. Keeps the verified pair in memory and serves them with the Tether browser UI. The portable executable needs Python 3. |
| Tether in your browser | Reuses the React controls for zoom, grid, rulers, comparison images, measurement and markup. Hosts the viewer inside a sandboxed frame. |
| App inside the frame | Runs the Swift app logic and draws the interface. Resizing and zooming keep the app running. Reloading starts that build over. |
| Coding agent | Reads the notes you explicitly save, edits the source, builds again and checks the new behavior. |

## The device sidebar and installation

Tether’s **New Simulator** dialog offers iPhone Duo, iPhone and iPad with a browser
runtime. A new simulator starts shut down. **Start** checks the server’s current
build ID and the viewer at `/builds/<id>/simulator` before recording that ID as the
installed app. That path and its sibling `licenses.txt` serve the same bytes as the
original endpoints. A different build cannot occupy the old path. Installation stores
a reference to the build in this tab. It creates no native simulator or system app.

Every running simulator has its own sandboxed frame and Wasm memory. Switching devices
hides the other frames and disables input to them. Timers may continue. **Quit** removes
the frame but leaves the simulator on. **Shut Down** also stops the simulator. The tab
remembers names, display choices and installed build IDs in session storage. A refresh
can restore those choices but cannot recover live memory or unsaved reviews.

| Tether choice | Cloud SwiftUI viewer | Standalone HTML or Wasm |
| --- | --- | --- |
| iPhone Duo | Foldable, initially open in landscape. Use the viewer to fold and rotate. | Tether’s 951 × 669 inner display and 466 × 678 cover, with fold and rotate controls. |
| iPhone | Phone | Tether phone frame |
| iPad | Tablet in portrait | Tether tablet frame |

The SwiftUI viewer draws its own device, so its sizes can differ from Tether’s.
Tether passes the initial display in the viewer URL. When the active viewer sends a
`swift-preview:device` message with `reload: false`, Tether records the display for
reviews and the next launch. The current frame keeps its URL and Swift state. Only
display hints are accepted. A reload request also needs a user gesture.

## The right sidebar

Both browser entries render the same **Inspector**. They share the tab bar, icons,
keyboard navigation, drag handle and panel controls. Each entry supplies the data and
actions it can actually provide. On narrow phones the same inspector opens below the app.

| Tab | What it does in a browser preview |
| --- | --- |
| Device Settings | Changes Tether’s appearance and design overlays. Quick Preview can switch among standalone iPhone, Duo and iPad layouts. The SwiftUI viewer owns its own device controls. |
| Info | Shows the viewport, zoom, session, source and build ID. Starts or shuts down the selected simulator. SwiftUI builds link to the runner’s license notices. |
| Apps | Installs, filters, launches, quits and restarts the selected app. Quit removes the frame. Relaunch starts fresh while keeping review notes in the tab. |
| Logs | Filters and follows Tether’s local preview events, including reloads and review saves. It has no access to the app console or device logs. |
| Network | Lists browser resource timings for the Tether page, viewer and review requests. It drops query strings and shows no request or response contents. A dash means the browser did not expose the HTTP status. |
| Review | Shares notes and regions with the markup overlay. Edit, add a region, delete, download JSON or save explicitly for the agent. |

There’s no device connection. Tools that require a native host, such as push
notifications, simulated biometrics and the accessibility audit, stay out of the tab bar.

## What crosses the boundary

- **Builds.** Tether checks the viewer and notices against one build ID. A mismatch
  stops startup. A new build gets a new Tether session. Keep the first one open until
  the second works. Reloading never recompiles the source.
- **Input.** The browser sends taps to the embedded viewer. Tether blocks app input
  during measurement and markup. Animations and timers can keep running. The viewer
  handles device selection, so Tether leaves its own device frame off for SwiftUI.
- **Reviews.** Marked regions use CSS pixels relative to the entire viewer, including
  the viewer controls. The JSON contains the build ID, viewport, shapes and comments.
  It contains no screenshot. You can download it or explicitly save it to a private
  directory when the server was launched with `--reviews`.
- **Access.** The server defaults to loopback. Opening it from another device requires
  a verified private preview route. The server never exposes the workspace, compiler
  or saved reviews.

## How this fits with regular Tether

The paired Tether browser uses WebAssembly for its remote protocol and video decoding.
It displays a device stream and sends input to a host. This experiment shares that
browser UI with a separate entry point. SwiftUI preview mode needs no paired device.

Use Xcode on a Mac for native builds, signing and installation. A browser run can
verify interactions in the supported SwiftUI subset. Native accessibility, device
logs, cameras and other platform integrations still need a native test.

## Code map

- [Build the portable executable](build.py) and [serve one selected app](preview.py).
- [Load the browser workspace](../../Packages/TetherRemote/Web/src/preview/main.tsx) and
  [fit the viewer and handle reloads](../../Packages/TetherRemote/Web/src/preview/preview.ts).
- [Render the shared sidebar](../../Packages/TetherRemote/Web/src/components/Sidebar.tsx),
  [create browser simulators](../../Packages/TetherRemote/Web/src/preview/PreviewSidebar.tsx),
  [manage their installs](../../Packages/TetherRemote/Web/src/preview/useSimulators.ts) and
  [retain live app frames](../../Packages/TetherRemote/Web/src/preview/PreviewFrames.tsx).
- [Render the shared inspector](../../Packages/TetherRemote/Web/src/components/Inspector.tsx)
  and [supply browser data](../../Packages/TetherRemote/Web/src/preview/PreviewInspector.tsx).
- [Reuse the design overlays](../../Packages/TetherRemote/Web/src/components/DesignSurface.tsx)
  and [save review notes](../../Packages/TetherRemote/Web/src/preview/PreviewReview.tsx).
- [Install and try it](README.md), including the standalone HTML and Wasm sample.
