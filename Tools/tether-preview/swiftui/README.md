# Preview a SwiftUI app without a Mac

Compile an app's Swift source to WebAssembly on Linux and use it in [Tether Preview](../README.md).
Swift's own WebAssembly SDK compiles the source. [SwiftUIWeb](https://github.com/iamcgn/swiftui-web),
an independent open-source implementation of SwiftUI's API, draws it in the browser. It is not
Apple's SwiftUI, so check the result in a simulator before you ship.

## Set up once

You need Ubuntu 24.04 or Debian 13 with curl, gpg, git, Make, Python 3.9 or later, Node.js 22.18 or
later, npm and pnpm 10.33. Allow about 4 GB of disk and 8 GB of memory. On another system, install
the pinned Swift version from swift.org first.

```sh
Tools/tether-preview/swiftui/setup-linux.sh
make web-preview
```

The first build also downloads the WebAssembly SDK and SwiftUIWeb. Each download is pinned to a
checksum or a commit, and Swift's archive is checked against its signing keys. They stay with the
builds in `~/.cache/tether/swiftui-web`, or in the folder named by `TETHER_SWIFTUI_CACHE`.

## From a cloud session

In Codex Cloud with the built-in SwiftUI runner, prefer the
[private Tether viewer](../README.md#open-a-private-preview-on-mobile).
Keep the runner on loopback. Use `--browser` on Tether's separate owner-only
port so taps and animation run in the user's tab. Check the app inside
Tether, then give the owner an **Open in Tether** link. Use Live on Desktop
if no owner-only link is available or the user needs recording or 3D folding.
For other Linux environments, follow the steps below.

These steps are for a coding agent on Linux that was asked to build an app and launch it on Tether.
They need no Mac, paired device, fleet invitation, plugin or Tether release. The first build can take
15 minutes, so run it in the background and don't stop it early. The session must be able to reach github.com, registry.npmjs.org,
download.swift.org and www.swift.org.

1. Get Tether and the Swift compiler. The last line printed is the folder of the checkout. The
   script gets pnpm itself when it is missing.

   ```sh
   git clone --depth 1 https://github.com/ldakhoa/tether ~/tether
   ~/tether/Tools/tether-preview/claude-plugin/skills/ios-preview/prepare.sh
   export PATH="$(ls -d ~/.local/share/tether/swift-*/usr/bin | tail -1):$PATH"
   ```

2. Write the app in SwiftUI, in one Swift file or one folder with a single `@main` App. Don't
   replace it with a web page: Tether compiles the Swift source.
3. Build it, then export Tether's page with the app inside. The second command stops if the folder
   already exists.

   ```sh
   cd ~/tether/Tools/tether-preview/swiftui
   build=$(./build.py build "$app" --name "$name" --release)
   ./build.py export "$build" "$page" --name "$name" --device iphone     # or iphone-duo, ipad
   python3 -m http.server 3000 --bind 127.0.0.1 --directory "$page"
   ```

4. Open `http://127.0.0.1:3000` in the session's desktop browser and wait until the device shows the
   app. Try its main action there, then leave the page open for the user. In Codex Cloud they open
   **Desktop** beside the chat and choose **Take over**. In Claude Code, publish the folder as a
   private Artifact.

## Build and open an app

```sh
cd Tools/tether-preview/swiftui
build=$(./build.py build sample/Stay.swift)
./build.py serve "$build" --port 3211
```

In a second terminal at the root of the checkout, set `build` to the ID that the first command
printed:

```sh
build/tether-preview --swift-port 3211 --build-id "$build" --name Stay
```

Pass one Swift file, or the source folder of one app target. Its asset catalogs and fonts come
along. After an edit, build again and serve the new ID on another port. A failed build leaves the
earlier ones as they were.

The first build of an app takes a few minutes, later ones only compile the edit. Add `--release`
for a page that is about half the size and starts sooner; its first build takes about three times
as long.

The viewer has an iPhone, an iPad and a foldable, which Tether shows as iPhone Duo. Changing,
rotating or folding the device keeps the app's state. **Reload App** starts the same build over.
**Full window** gives the app the whole page, and a phone starts with it.

## See each edit in the running app

```sh
python3 -m venv build/preview-env
build/preview-env/bin/python -m pip install playwright
build/preview-env/bin/python Tools/tether-preview/swiftui/build.py watch path/to/App --device iphone
```

Run it at the root of the checkout after `make web-preview` and open the printed URL. Save a Swift
file, and the app that is open in Tether changes without starting over: it stays on its screen, with
its state and scroll position. Every open simulator changes. If the source does not compile, Tether
shows the first error and the app keeps running. Control-C ends both the server and Tether.

Text, layout and logic are the quickest to change. New stored properties, enum cases and edits to
the `App` take longer, because the app's own code is compiled again. A changed property starts from
its new value. A changed asset or resource builds the app again and restarts it, and reloading the
tab starts the latest version from its beginning. [How it works](hot/README.md) has the details.

This works in Live mode, where the app runs on this computer. An app that runs in the user's own
browser gets no new code: not in browser mode, which private Cloud links use, and not in an exported
page, which is plain files. Build it again to change it there.

## Share the page without a server

```sh
./build.py export "$build" stay-page --name Stay --device iphone-duo
```

This writes Tether's page and the app as plain files for any static host, at the root or in a
subfolder. The 3D iPhone Duo is written as text, for hosts that give visitors only text and pictures. The page has the same interface as Tether Preview, but the app runs in the visitor's own
browser: each simulator that is started gets its own copy, out of sight, and Tether shows its
picture on the device and passes on touches and keys ([hosted.js](hosted.js), [screen.js](screen.js)). A new
picture is shown at each refresh of the display, as far as the browser can draw the app that fast. In a Claude Code cloud session, ask for a preview of a SwiftUI app: the
[ios-preview](../claude-plugin/skills/ios-preview/SKILL.md) skill builds it, checks it and puts
these files in a private Artifact. Notes can't be saved for an agent from an exported page.

## Limits

- Package dependencies, Xcode build settings and more than one target are not read.
- `#if os(iOS)` is false, because the app is compiled for WebAssembly.
- The page has no network access. UserDefaults and files last until the app is reloaded.
- SF Symbols are drawn with Lucide icons and Apple's fonts are never included.
- SwiftUIWeb's [support table](https://iamcgn.github.io/swiftui-web/progress/) lists what it covers.

## Check a change

```sh
cd Tools/tether-preview/swiftui
python3 -B -m unittest test_build test_hot
node --test viewer.test.mjs
```

`make test-web-preview` at the root of the checkout runs these too. It also checks
[hosted.js](hosted.js) and [screen.js](screen.js) against the
[types](../../../Packages/TetherRemote/Web/src/preview/appScreen.ts) of what Tether's page and the app
send each other. Change a command there first, then on each side.

[build.py](build.py) answers at `/simulator` and `/licenses.txt` and derives the build ID from the
two files, which is what Tether Preview verifies for every SwiftUI build.
