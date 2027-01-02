# Tether Preview

Run a SwiftUI web build in Tether on iPhone, iPad or a folding iPhone Duo.
The private Cloud link runs the app inside the device frame in your browser.
Taps and animations stay in the tab, so they can continue even when the
connection slows down. The preview runs independently of any paired devices.

| Mode | Where the app runs | Use it for |
| --- | --- | --- |
| `--browser` (default with `--portal-status`) | A sandboxed frame in your tab | Interactive apps and games, Duo cover and inner displays, rotation, zoom and markup |
| `--live` (default on loopback) | Chromium on the preview computer | [Tether Live](https://tethercli.space/live/) with 3D folding, recording, view inspection and optional local agent access |
| `--direct` | The complete runner in your tab | The SwiftUI runner's own display controls |

You don't need a Mac to try it with your own SwiftUI app. Ask for it
[in Codex Cloud](#run-swiftui-in-codex-cloud) or
[in Claude Code on the web](#run-swiftui-in-claude-code-on-the-web).

[How it works](ARCHITECTURE.md) · [SwiftUI sample](Rounds.swift) · [Lakeside pricing code](Rates.swift)

## Try it

From the root of this checkout, build the executable with Node.js 22.18 or later,
pnpm 10.33 and Python 3.10 or later. If you have the packaged `tether-preview` file,
skip the build and use its path in the last command.

```sh
make web-preview
python3 build/tether-preview --browser --demo --device iphone-duo
```

Open the printed URL on the same computer. In [Lakeside](../LakesideDemo/README.md),
tap **+** to go from $384 to $512. Choose **Fold**, add another night and
choose **Unfold**. Both displays should show $640. Control-C ends the server.

To try the Live tools with the same sample, run

```sh
python3 -m venv build/preview-env
build/preview-env/bin/python -m pip install playwright
build/preview-env/bin/python build/tether-preview --demo --device iphone-duo
```

Live uses Chrome on macOS and the system `chromium` on Linux. On a Linux guest
without Chromium, install it with `build/preview-env/bin/python -m playwright install chromium`.
If the guest already provides Python Playwright and Chromium, use that Python directly.
Run only a trusted build on an isolated computer. Live uses Playwright's default Linux
browser settings. The app has its own disposable browser context and document sandbox.

In Live, use **Partially Open**, **Closed** and **Open** on the bottom toolbar
for the same test. Run `make test-web-preview` to check the package
without a compiler, simulator or paired device.

To work on your own app, [watch its source](swiftui/README.md#see-each-edit-in-the-running-app).
Tether then loads each saved edit into the running app.

## Run SwiftUI in Codex Cloud

### With the Tether Preview plugin

If your workspace offers **Tether Preview**, connect it in
[Plugins](https://chatgpt.com/plugins) in the same workspace as your Cloud chat.
Installing it locally only makes it available on that computer.

1. Open the project in a new Cloud chat and select **+ → Tether Preview**.
2. Ask **“Preview my app in Tether on iPhone Duo.”** You can also start from
   an empty project with **“Build me a tip calculator and launch on Tether.”**
3. Select **Open in Tether** while signed in as the Cloud environment owner.
   Try an action in the app, choose **Fold** and **Unfold**, and check the
   result. If the link is unavailable or access is denied, use **Desktop →
   Take over** and select the Tether tab in Chromium.

For an app preview, the Cloud computer needs the SwiftUI preview compiler
and either an owner-only HTTP preview or Desktop. On first use, the plugin
builds Tether from a pinned GitHub revision,
with dependencies from npm. See [setup and packaging](codex-plugin/README.md)
for prerequisites and the separate package with an included runtime.

You can also ask **“In Tether, will a fixed 80 × 44 button at x 420, y 14 fit
both iPhone Duo displays?”** The [layout tools](layout-mcp/README.md) can
answer from the numbers alone. Measuring a running app requires your permission
for local inspection and a separate choice about sending its bounds.

### With an attached preview package

Attach the Tether Preview ZIP to a private Cloud chat with the SwiftUI compiler.
You can paste this request into the chat.

> Verify the attached package against SHA256SUMS. Use the iPhone and iPad apps
> and games skill to compile Rounds.swift and serve its verified build on loopback.
> Follow the Tether README to run the packaged tether-preview with --live,
> --device iphone-duo, --agent and --reviews private-reviews. Open Tether on
> the Cloud desktop beside this chat. Leave both sidebars and the bottom toolbar
> visible. Tap Add point, then Save round. Switch to Partially Open, then Closed.
> Add a point on the cover and reopen. Check that the first round and the current
> score both show 1. Use only browser simulators. Keep the desktop private
> and leave the working tab open.

If the environment lacks the SwiftUI compiler, use the Lakeside command above to
check the interface. That check doesn't verify a SwiftUI build.

### From the command line

1. Choose a Cloud environment that provides the **iPhone and iPad apps and games**
   skill and SwiftUI compiler. Follow that skill to build [Rounds.swift](Rounds.swift)
   and serve the successful build on loopback. Keep its 64-character build ID.
2. Set `port` to the runner's port and `build` to the ID. Start Tether on another
   loopback port. The following example assumes a packaged executable and a Python
   environment with Playwright.

   ```sh
   python3 ./tether-preview --live --swift-port "$port" --build-id "$build" \
     --name Rounds --device iphone-duo --agent --reviews private-reviews
   ```

3. Open the printed Tether URL in the **Cloud desktop** browser. In the Cloud
   conversation, open **Desktop** alongside chat. Select **Take over** to interact
   if the agent has control. The browser should show one device and one toolbar.
   Check the app name and build in **Info**. The first launch of a large build
   can take up to two minutes. Wait for the first app image before testing taps.
4. Tap **Add point** once, then **Save round**. Check that the first row shows one
   point and the current score returns to zero. Change the theme and fold the device.
   Both the score and theme should survive the transition.
5. To try another build, compile the edited Swift source and verify it on a different
   loopback port. Launch Tether with the new port and ID. Keep the previous preview
   until the new one passes. Relaunch in **Apps** always restarts the installed build.

### An iteration to try

> In **Review**, mark the score and ask for a running total of saved rounds. Save the
> note. Read it and change the Swift logic. Rebuild, save rounds of 1, 2 and 3, and
> verify that the total reaches 6. Block a fourth save. Undo the last round and check
> that the total falls to 3 and the editable score becomes 3. Check that Reset clears
> both values. Record the isolated demo screen through the edit, rebuild and test.

The compiler supports a subset of SwiftUI. Xcode is still required to build and sign
a native app. The bundled Lakeside example uses HTML controls and a Swift function
compiled to WebAssembly for pricing. It lets you test Tether without the Cloud compiler.

## Run SwiftUI in Claude Code on the web

1. Add the **tether-preview** plugin to your claude.ai account and allow `download.swift.org` in your
   cloud environment. [The plugin's guide](claude-plugin/README.md#set-up-once) has both steps, and
   you do them once.
2. Start a cloud session on the repository with your app, at [claude.ai/code](https://claude.ai/code)
   or under **Code** in the Claude app, and ask: "Preview my app in Tether on iPhone Duo."
3. Open the Artifact that Claude links to. It is private until you share it, and it opens in a
   browser on a computer or a phone. The app runs inside the page, so there is no server to keep
   alive.
4. Wait for "Loading" to disappear, then tap the app and use **Closed**, **Partially Open** and
   **Open** below the device.
5. Ask for a change in the same session. Claude loads it into the page you have open, and the app
   stays on its screen with its state. The link stays the same.
6. Or mark the change on the page, also on a phone: choose **More Actions → Review Screen**, draw on
   the app, write what to change and choose **Save**. Claude gets
   [the notes](swiftui/README.md#send-notes-from-a-shared-page) as a comment, changes the app and
   answers there.

In a session on Tether itself, the skill is already there. The first preview takes several minutes.
A page from Claude has no **Agent** connection, so Claude can't use the app in your tab. The
[guide to the compiler](swiftui/README.md) has the commands and the limits.

## Use another simulator

Open the device sidebar and choose **+ → New Simulator…**. Select **iPhone Duo**,
**iPhone** or **iPad** with the **Browser · WebAssembly** runtime. Give it a name,
choose **Create**, then **Start**. Tether installs the selected build and launches it
in its own frame or Live browser context. The launch flags are `--device iphone-duo` (default),
`--device iphone` and `--device ipad`.

Each running simulator has its own app state. The tab remembers its list of installs
across a refresh. Refreshing restarts the selected running app. Quit, shut down or close
the tab to discard live state. Save reviews before reloading or switching builds.

Use the top-right button to toggle the inspector. On wide screens drag its left edge to
resize it. On a narrow screen it opens below the app. See
[the inspector guide](ARCHITECTURE.md#the-inspector) for supported actions.

## Give an agent access

`--agent` is optional and works only with Live on loopback. Keep one visible preview tab.
Use the command in **Agent → Set Up…** or the socket path printed by this server.
The helper speaks MCP over standard input and output. The standalone Tether CLI
can use the same socket without launching a device host.

```sh
python3 ./tether-preview mcp --socket "$sock"
```

```sh
tether --no-launch --socket "$sock" devices --json
tether --no-launch --socket "$sock" elements --refs --json --device "$id"
tether --no-launch --socket "$sock" fold half-open --device "$id"
```

Set `id` to the selected simulator's exact ID. Agent access lets other processes
running as your user inspect and operate that app. Stop the server to end access.

With `--reviews private-reviews`, saving a review writes a separate JSON file to
a private directory owned by the current user (mode 0700). Check the context options
before saving. The file can include marked crops, a screenshot, recent Tether events
and display timings. The server prints the filename and keeps these files off HTTP.
Treat review text and app content as user data.

## Open a private preview on mobile

For a direct link on mobile or desktop, use Codex Cloud with the built-in
SwiftUI skill. Build the target and serve it on a free loopback port. Run
`make web-preview` first, using writable `XDG_DATA_HOME` and `XDG_CACHE_HOME`
directories if the home directory is read-only. Set `port` and `build` to
the runner port and build ID, and `name` to the app name. Reserve the
configured HTTP port for Tether.

Use the Cloud skill's current owner-only HTTP preview checks. Keep the compiler's
runner on loopback. For Tether's separate, free HTTP preview port, save the current
environment ID, observation status, any portal error and the single matching HTTP
portal to a private JSON file at `$status` as directed by the skill. Set `preview_port`
to that HTTP port and run this from the checkout root within 30 seconds.

```sh
python3 -I build/tether-preview --browser --swift-port "$port" --build-id "$build" \
  --name "$name" --device iphone-duo --port "$preview_port" --portal-status "$status"
```

Remove the status file after launch. Only a verified `--portal-status` can bind
beyond loopback. Omit `--agent`. Open the Tether root in the chat's Web preview
and check the app responds inside the device frame. Recheck access before
returning the exact HTTPS link and the unmodified `/licenses.txt` on that origin
to its owner. Use the same command without `--port` or `--portal-status` to
try browser mode on loopback.

Open the link while signed in as the owner. A new tab starts with fresh app state.
If sign-in blocks verification, say which checks ran locally. For denied access,
open the same viewer on loopback in **Desktop** in the original Cloud chat. Stop serving if
permissions change. This is a one-off launch. Recheck the portal after wake.

## Other inputs

Use `--html path/to/index.html` for a single trusted HTML file with its scripts,
assets and WebAssembly runtime inline. External resources and persistent app storage
are blocked. A bare Wasm module needs an HTML host.

For a portable Python-only check, pass `--direct`. This opens a smaller viewer with
the Swift runner's own controls. It needs Python with zlib and has no Live display
provider, 3D toolbar or agent socket.
