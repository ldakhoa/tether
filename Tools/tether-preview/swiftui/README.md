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
The built-in runner takes no edits while the app runs. For hot reload,
[set up Tether's compiler](#set-up-once) and run
[`build.py watch`](#see-each-edit-in-the-running-app) with `--browser` instead.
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

Pass one Swift file, or the source folder of one app target. Its asset catalogs, fonts, strings, Core
Data models and other files come along, and colors and images have the names that Xcode gives them,
such as `Color(.accent)`. If there is an Xcode project around the folder, the target's Swift files
that are kept elsewhere, such as one that it shares with a widget, are compiled too, and files that
only another target has are not. After an edit, build again and serve the new ID on another port. A failed build
leaves the earlier ones as they were.

The source is compiled as for an iPhone simulator: `#if os(iOS)` and
`targetEnvironment(simulator)` are true, and so is `#if DEBUG` unless you add `--release`. It can
import most of Apple's frameworks that SwiftUI apps use, among them Charts, MapKit, SwiftData,
StoreKit, WidgetKit, AVFoundation, SceneKit and CryptoKit. They come from SwiftUIWeb as well. Some
work, such as Charts, and others only let the app compile, such as HealthKit. SwiftUIWeb's
[support table](https://iamcgn.github.io/swiftui-web/progress/) says which.

### Swift packages

The packages that the app imports are compiled with it ([packages.py](packages.py)):

- packages in the app's own repository
- packages that its Xcode project gets from GitHub or another Git server, in the versions of its
  `Package.resolved`, or else the newest ones that the project allows

An app without an Xcode project names them in a `Package.swift` beside or above the folder of its
source, which is one of the targets:

```swift
// swift-tools-version: 6.1
import PackageDescription

let package = Package(
    name: "Notes",
    dependencies: [.package(url: "https://github.com/apple/swift-collections", from: "1.3.0")],
    targets: [
        .executableTarget(name: "Notes", dependencies: [.product(name: "OrderedCollections", package: "swift-collections")],
                          path: "Notes"),
    ]
)
```

SwiftPM gets them, so the computer has to reach the servers that they are on. A package has to be
Swift or C. One that is a compiled binary, a macro or Objective-C is left out, and the compiler's
error says so if the app needs it. One that calls the Objective-C runtime, for example with
`#selector`, does not compile. Firebase, MapLibre, SDWebImage and Sentry are among all those, and
SwiftUIWeb has stand-ins of its own for them.

Each device keeps its edges clear as iOS does: bars, sheets and text stay below the Dynamic Island
and above the home indicator, while backgrounds and lists go on under them.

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

The first run gets the runtime that all your apps share. Linux computers download it if there is
[a build for them](hot/README.md#the-runtime-is-built-once). Others build it, which takes a few
minutes. After that a new app opens in seconds.

Text, layout, logic and assets are the quickest to change. New stored properties, enum cases and
edits to the `App` take longer, because more of the app is compiled again. A changed property starts
from its new value, and reloading the tab starts the latest version from its beginning. An app with
an application delegate, a `main.swift` or a UIKit start is opened again for many edits. An edit to a
package in the app's repository loads too, and opens the app again if it is more than a change to
what functions do.
[How it works](hot/README.md) has the details.

This works wherever the app runs: on this computer in Live mode, which is the default, and in the
browser with `--browser` or `--direct`. For a private Cloud link, pass the `--port` and
`--portal-status` that [the link needs](../README.md#open-a-private-preview-on-mobile) to
`build.py watch` instead of starting `tether-preview` yourself. Do that once the runtime is built,
because the status file is only good for 30 seconds. A build of Codex's own SwiftUI runner does not
take edits.

## Open one screen from its `#Preview`

In Live mode and on a shared page, the inspector's **Previews** tab shows a picture of every `#Preview` and
`PreviewProvider` in the app. Click one to open that screen on the device, without signing in or
tapping through the app to reach it. It is the running view, so you can use it, rotate it and change
its appearance. **Show App** goes back to the app, which starts from its beginning.

An edit changes the pictures and the preview that is open, and the preview keeps its state as the app
does. A preview that stops says so on its card and leaves the others alone. Previews work even if the
app itself can't be shown, for example because its first screen needs a package that is left out.

An [agent](../README.md#give-an-agent-access) has the same with `list_previews`, `open_preview` and
`capture_preview`, which takes the picture without changing what the device shows. There is no
**Previews** tab with `--browser` and `--direct`, or in a page from `build` or `export`.

## See one screen in every look

Choose **Looks** in the **Previews** tab. It shows the preview that is open, or the first screen of
the app, on an iPhone, an iPad and both displays of iPhone Duo: in light, in dark, with large text
and in another language of the app, which you can choose. Click a picture to use the app that way. The
device folds if it has to, and a look on another device opens its simulator. The pictures change with
each edit.

**Text Size** and **Language & Region** in the device's settings change one thing at a time, and the
app keeps its state. An agent asks for one look with the `display`, `appearance`, `text_size` and `language` of
`capture_preview`, and changes the app itself with `set_device_setting` and `set_device_language`.

An app with an application delegate or a UIKit start is opened again for another language.

## Compare two versions in pictures

```sh
./build.py pictures path/to/App changes --before path/to/the/earlier/App --look light dark
```

This writes a picture of the app's first screen and of each `#Preview` that is not the same in both
versions, and `index.html`, which shows them beside each other. Without `--before`, it writes every
picture. It needs Playwright and Chromium or Chrome. On GitHub, an action does this for
[each pull request](../../../docs/preview-pull-requests.md) and shows the pictures in a comment.

Each picture comes from a page of its own, where time and random numbers are always the same
([still.js](pictures/still.js)).

## Find the code of a view

Choose **Select View** in the inspector's **Code** tab, and then a view on the screen. The tab lists that
view and the ones around it, each with its Swift file and line. Point at one to see its frame on the
device. The lines are those of the source as it is now, also after an edit, and a view stays selected as
long as it is still in its place. Code in a package of the app's own repository is found too. What
SwiftUI draws by itself, such as a back button, counts as part of the view that it belongs to, and the
views of a UIKit app are found where they are SwiftUI's.

An agent knows which view you selected, so select a button and ask it to make this one larger.
`view_code` gives it that view, or the view at a point, and `describe_ui` says for each element where
its code is. If your agent is not connected to this page, **Copy for Agent** copies the view's name and
place for your message. The tab is there wherever the **Previews** tab is.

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
these files in a private Artifact.

## Change a shared page while it is open

```sh
./build.py share path/to/App stay-page --name Stay --device iphone
```

The first run writes a folder like the one above, about 30 MB because it has the whole runtime. Edit
the app and run the same command again. It compiles the edit and brings the folder up to date, and
says so if there is nothing to do. How an open page gets the edit depends on where the folder is:

- **On a web server of yours**, the page looks for edits every two seconds. Serve the folder itself,
  or copy `parts` and then `edits.json` there after each run.
- **In a Claude Artifact**, the page reads edits from the Artifact's database. Declare one whose
  `parts` and `edits` everyone who may see the page can read and only the owner can write. Every
  later run prints the documents to write there, as a list of calls in their order, and the file that
  has each one. They are printed again until a run with `--sent` says that they arrived, so a call
  that failed is not lost. Do not publish the folder again for an edit: that would reload the page.

The app keeps its state, as with `watch`. Whoever opens the page later starts with the latest edit.
Use `export` for a finished app that has to load fast.

## Send notes from a shared page

In a Claude Artifact, a review reaches Claude. Choose **More Actions → Review Screen** in the page,
draw on the app, write a note for each mark and choose **Save**. The page posts the notes as one
comment on the Artifact and sends it to Claude, which changes the app and answers under the comment.
Each note names the view that it marks with its Swift file and line, and the comment names a picture
of the screen with the marks. If you edit the review, the new text goes under the same comment.

For this, declare `comments` and `assets` for the Artifact, beside its database:

```json
{"comments": {}, "assets": {}}
```

Claude asks once whether the page may comment for you. Only people who can edit the Artifact can send
notes to Claude. From others who may comment, a review is posted as a comment that the owner can send
on. Everyone who can open the Artifact can read its comments. If there is no way to comment, the page
says so, and **Copy Prompt** in the **Review** tab copies the notes for your agent. On any other host a
review stays in the page.

[claudeNotes.ts](../../../Packages/TetherRemote/Web/src/preview/claudeNotes.ts) does this in Tether's
page. In Live mode an agent reads the same notes, also with their lines of code, with `get_review`.

## Limits

- Of Xcode's build settings, only the compilation conditions and the settings for concurrency are
  read. Extensions, such as widgets, are not shown.
- A Swift package that is a compiled binary, a macro or Objective-C [is left out](#swift-packages).
- In a Swift package, a `#Preview` is listed and a `PreviewProvider` is not.
- WebAssembly has no Objective-C, so code with `#selector` does not compile.
- The page has no network access: a map has no tiles and a web view stays empty. UserDefaults and
  files last until the app is reloaded.
- On iPhone Duo, an app's bars stay at the top and bottom. iOS moves them to the side.
- SF Symbols are drawn with Lucide icons and Apple's fonts are never included.
- SwiftUIWeb's [support table](https://iamcgn.github.io/swiftui-web/progress/) lists what it covers.

## Check a change

```sh
cd Tools/tether-preview/swiftui
python3 -B -m unittest test_build test_hot test_packages test_pictures
node --test viewer.test.mjs
```

`make test-web-preview` at the root of the checkout runs these too. It also checks
[hosted.js](hosted.js) and [screen.js](screen.js) against the
[types](../../../Packages/TetherRemote/Web/src/preview/appScreen.ts) of what Tether's page and the app
send each other. Change a command there first, then on each side.

[build.py](build.py) answers at `/simulator` and `/licenses.txt` and derives the build ID from the
two files, which is what Tether Preview verifies for every SwiftUI build.
