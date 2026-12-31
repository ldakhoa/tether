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
where they are and pass only the app target's folder. Use a labeled `Button` for everything that is
tapped. Let backgrounds ignore the safe area and keep text and controls inside it.

## Build and check

```sh
cd "$tether/Tools/tether-preview/swiftui"
build=$(./build.py build "$app" --name "$name")          # 64 characters; anything else is a failure
./build.py export "$build" "$folder" --name "$name" --device iphone     # or iphone-duo, ipad
python3 -m http.server 3000 --bind 127.0.0.1 --directory "$folder"      # in the background
```

If the build fails, fix the Swift source and leave the last working preview alone. Open
`http://127.0.0.1:3000` in the installed Chromium and wait until the device shows the app instead of
"Loading". Then use it through Tether's picture of the device: the first tap changes the state
exactly once, the main action works, typing reaches a text field, and the state survives Rotate or,
on an iPhone Duo, Closed, Partially Open and Open. Look at a screenshot. Stop only the servers you started.

While you change an app many times, `./build.py watch "$app" --device iphone` is quicker than building
and exporting each time. It needs Python Playwright, prints Tether's URL and loads every saved edit
into the running app, with its state. Read its output to see whether an edit compiled. Restart it
to check a first launch, and still build and export what you give to the user.

## Give it to the user

```sh
build=$(./build.py build "$app" --name "$name" --release)
./build.py export "$build" "$release" --name "$name" --device iphone
```

Create an Artifact from every file in `$release`, each under its path in that folder, with
`index.html` as the page. It is private to the user, opens on a phone, and needs no server. For an
edit, export to a new folder and update the same Artifact, removing files that are gone, so that the
link stays the same. If this session cannot create Artifacts, build with `-o App.html` and send that
one file: it has the app and its device controls, without Tether around them.

Tell the user what you tried in the app, what SwiftUI parts are missing or look different, and that
closing the page discards the app's state.
