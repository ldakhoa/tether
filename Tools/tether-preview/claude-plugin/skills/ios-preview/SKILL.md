---
name: ios-preview
description: Build an iPhone, iPad or iPhone Duo app in SwiftUI on Linux and give the user a private page where they can use it inside Tether, with no Mac. Use in a cloud session when asked to make, change, run or preview a SwiftUI app or game. Not for native Xcode builds, tests in Apple's simulator, or source-only work.
---

# Preview a SwiftUI app in Tether

Compile the user's own Swift files. Never show an HTML imitation of the app. The page draws it with
an independent implementation of part of SwiftUI, so say that a native build still needs Xcode.
[The guide](https://github.com/ldakhoa/tether/blob/main/Tools/tether-preview/swiftui/README.md) lists what is not supported.

## Set up once per machine

```sh
tether=$("${CLAUDE_SKILL_DIR}/prepare.sh" | tail -1)      # Tether's source, Swift and Tether's page
export PATH="$(ls -d ~/.local/share/tether/swift-*/usr/bin | tail -1):$PATH"
```

An empty `$tether` is a failure. Run it in the background if a command may only take two minutes, and
use full paths for `$app` and the output folders below. If it stops because a host is
blocked, do not work around that. Tell the user which one to add to **Allowed domains** in the
environment's settings, and that a new session then has it.

## Write the app

One `@main` App with a `WindowGroup`, in one Swift file or one folder. Keep an existing app's files
where they are and pass only the app target's folder. Swift packages that its Xcode project or a
`Package.swift` around the folder names are compiled with it. Use a labeled `Button` for everything that is
tapped. Let backgrounds ignore the safe area and keep text and controls inside it. Give each screen a
`#Preview` with sample data: the **Previews** tab beside the device opens it directly.

## Build and check

```sh
cd "$tether/Tools/tether-preview/swiftui"
./build.py share "$app" "$folder" --name "$name" --device iphone        # or iphone-duo, ipad
python3 -m http.server 3000 --bind 127.0.0.1 --directory "$folder"      # in the background
```

The first run on a machine downloads the runtime, or builds it, which takes a few minutes. Later
apps and edits take seconds. Keep `$folder` inside the working directory and out of the user's
commits. To change the app, edit its Swift files and run the same `share` command again: the page
that is open loads the edit within a few seconds and keeps its state. If the build fails, fix the
Swift source. The page stays as it was.

Open `http://127.0.0.1:3000` in the installed Chromium and wait until the device shows the app
instead of "Loading". Then use it through Tether's picture of the device: the first tap changes the state
exactly once, the main action works, typing reaches a text field, and the state survives Rotate or,
on an iPhone Duo, Closed, Partially Open and Open. Look at a screenshot. Then choose **Previews** and
**Looks** beside the device, which shows the screen on every display, in dark, with large text and in
the app's other languages, and fix what is cut off or hard to read. Stop only the servers you started.

## Give it to the user

Create an Artifact from every file in `$folder`, each under its path in that folder, with
`index.html` as the page. It is private to the user, opens on a phone, and needs no server. Then
declare its database, which is how edits get to the page:

```json
{"db": {"rules": [{"path": "edits", "read": "view", "write": "owner"},
                  {"path": "parts", "read": "view", "write": "owner"}]}}
```

For an edit, run `share` again. It prints a list of calls. Send them one after the other, each with
the tool that writes files to an Artifact's database (`db_write_files` takes them as they are). If all
of them succeeded, add `--sent` to the next `share`, which then prints only what is new. If one failed
or you are not sure, leave `--sent` out: `share` prints everything that the page may lack, also
without another edit. A page that the user has open changes within seconds and keeps its state, so do
not update the Artifact itself: that reloads the page. Update it, with every file of `$folder` and
without the ones that are gone, only if you cannot write to its database. Say what changed, and whether
the app opened again, which `share` tells you.

When the user is done with changes, or wants to share the app with others, offer a release. It has
no database and takes no edits, but it is less than half the size:

```sh
build=$(./build.py build "$app" --name "$name" --release)
./build.py export "$build" "$release" --name "$name" --device iphone
```

If this session cannot create Artifacts, build with `-o App.html` and send that one file: it has the
app and its device controls, without Tether around them.

Tell the user what you tried in the app, what SwiftUI parts are missing or look different, and that
closing the page discards the app's state. For a change to one thing on a screen, they can select it in
the **Code** tab beside the device and paste what **Copy for Agent** copies, which names the file and line.
