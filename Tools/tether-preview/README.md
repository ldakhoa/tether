# Tether Preview

Run a web build in one or more Tether browser simulators. The [paired page](../../Packages/TetherRemote/Web/README.md)
and this experiment share the device sidebar, New Simulator window, inspector, zoom
buttons, device geometry, Design Tools and Visual Review.
It works without a Mac, a device server or a pairing code. It has no access to a native device,
its UI tree or its logs.

See [How Tether Preview runs a SwiftUI app](ARCHITECTURE.md) for the diagram and review workflow.

## Install

Build once on Linux or macOS with Node.js 22.18 or later, pnpm 10.33 and Python 3.9 or later.
Run these commands at the root of this checkout.

```sh
make web-preview
bin=$(mktemp -d)
install -m 755 build/tether-preview "$bin/tether-preview"
"$bin/tether-preview" --demo
```

Open the printed loopback URL in a browser on that computer. Stop the foreground command
with Control-C. The executable is a portable Python zip application. The receiving machine
needs only Python 3 with zlib. To rebuild and check the adapter, run `make test-web-preview`.

The [Lakeside](../LakesideDemo/README.md) demo uses HTML for its controls and a small
Swift function compiled to WebAssembly for the price. [Rates.swift](Rates.swift) shows
how to reproduce that function. Add a night to change the total from $384 to $512.
Use the inspector to change from iPhone to iPad. The stay survives the resize.

## Create an iPhone Duo

1. Open the sidebar with the top-left button. Choose **+ → New Simulator…**.
2. Choose **iPhone Duo** and **Browser · WebAssembly**. Give the simulator a name
   and press **Create**.
3. Press **Start** on the new simulator. Tether checks the build, installs it for that
   simulator and launches the app. **Apps → Install and Launch** does the same thing.
4. In Lakeside change the number of nights, then use **Fold** and **Unfold** to check
   the cover and inner screens. In a SwiftUI build use the viewer's **Foldable** controls.
5. Switch between simulators. Each running app keeps its own state. Check **Info** for
   the installed build and **Logs** for the install and launch events.

For a direct launch, pass `--device iphone-duo`, `--device iphone` or `--device ipad`.
For example, `build/tether-preview --demo --device iphone-duo` opens Lakeside on the
inner display. Omitting the flag starts **Quick Preview**.

A browser simulator lives in the current tab. Closing the tab discards it. Refreshing
the page restarts the selected running app and leaves the other installs stopped.
**Quit** and **Shut Down** discard live app state. Save your notes before refreshing,
deleting a simulator or opening a different build.

Open the inspector with the top-right button or Option-Command-I. Drag its left edge
to resize it. The arrow keys move between tabs when a tab has focus. Try **Apps**
to quit and relaunch the build, **Logs** to check Tether's events and **Network**
to inspect the page's request timings. See [the sidebar guide](ARCHITECTURE.md#the-right-sidebar)
for the capabilities of each tab.

## Preview SwiftUI in Codex Cloud

Use the Cloud **iPhone and iPad apps and games** skill to build the actual Swift source.
Use that environment's installed runner and its access checks. The preview supports a
subset of SwiftUI. Native builds, signing and installation still need Xcode.

1. Get the runner's successful 64-character build ID. Serve the selected build on a free
   loopback port using the runner. Keep the listener and its terminal session together.
2. In a second terminal, set `port` to the runner's port and `build` to that build ID.
   Start Tether on a separate port. Use the installed executable or the one in `build/`.

   ```sh
   build/tether-preview --swift-port "$port" --build-id "$build" --name Rounds --device iphone-duo
   ```

3. Open Tether's printed address in the Cloud browser. Check the first tap changes the
   count exactly once. Use the SwiftUI viewer's built-in device and rotation controls.
   Tether fits the entire viewer, including its controls, to avoid a second device frame.
4. For edits, leave the working preview running. Build and test the new app on loopback
   using the runner's update procedure. Start Tether with the new verified port and ID
   and open that URL. Stop the old listener you started after checking the new one.
   **Reload App** restarts the build selected at launch. Save notes before changing builds.

Tether reads only the local runner's `/simulator` and `/licenses.txt` responses. The viewer
and notices must match the build ID together. They stay in memory and retain the runner's
sandbox and license link. If verification fails, check which build the runner is serving.
Tether never fetches a compiler or serves the source tree.

### Review from a mobile browser

Open the private HTTPS link returned by the Cloud task in a browser signed into the
same account. Use the top-left button for simulators. The top-right button opens the
inspector below the app on a narrow screen. Close it again to give the viewer the full
height. Use the pencil to mark a region, type a note and save it. A new tab starts
a new session, so the link opens the selected build with fresh app state.

For a private, owner-only HTTP preview, follow the Cloud skill's portal checks. Keep the
compiler's runner on loopback. For Tether's separate, free HTTP preview port, save the
current environment ID, observation status, any portal error and just the matching HTTP
portal as directed by the skill. Add `--port "$preview_port" --portal-status "$status"` to
the Tether command within 30 seconds. Remove the private status file after launch.
Only this explicit mode binds beyond loopback. Recheck the portal before sharing its
exact HTTPS link and the unmodified `/licenses.txt` on that origin with the owner. Stop
serving if access changes. This is a one-off session. Check access again after wake.

### Try a logic change in Cloud

Give the agent the installed executable or a checkout of this branch in a Cloud environment
that has the SwiftUI runner. A task can start with this request.

> Build a small SwiftUI scorekeeper with increment and reset. Open the verified build in
> Tether Preview on iPhone Duo, with a private review directory. Confirm the first tap adds
> one. Save a review asking for a three-round limit, a total and Undo. Read that note and
> implement the change in Swift. Rebuild, then save scores of 1, 2 and 3. Check that a
> fourth save is blocked and Undo restores 3 for editing. Verify that changing the theme
> and folding the display preserve the scores. Record the browser, return the private
> preview link and include the runner’s license link.

The runner is an environment capability. If it is missing, select a Cloud environment
with the SwiftUI toolchain. `--demo` tests the browser and cannot compile SwiftUI.

## Preview another WebAssembly app

Use `build/tether-preview --html path/to/index.html` for **one self-contained file**.
Inline the scripts, WebAssembly and assets. A bare `.wasm` needs an HTML host and its
runtime. The sandbox allows scripts, blocks network requests and gives the app an opaque
origin. A site that fetches separate files or needs persistent browser storage won't work.

## Review the result

Use Design Tools for a grid, rulers, measurement and a local design overlay. Mark Up
blocks input while the app stays live, so timers and animations can keep running. Notes
refer to CSS pixels from the upper left of the viewer. They include the build, viewport,
display hints, shapes and comments. Select a note in **Review** to return to its region.
Open its context menu to add another region. Use **Download Notes** to keep them as JSON.

To let someone save a review for an agent, add `--reviews "$directory"` with a private
directory owned by the current user (mode 0700). **Save for Agent** writes a new file
there only when pressed. The server prints its filename and never serves saved notes or
captures screen pixels. Treat review text as user content. The agent can read the saved
file locally. There is no automatic submission to a device or external service.
