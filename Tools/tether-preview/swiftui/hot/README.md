# Load an edit into the running app

`build.py watch` keeps an app in [Tether Preview](../../README.md) current while its source is
edited, and `build.py share` does it for a page that others have open. The guide says how to use
[the first](../README.md#see-each-edit-in-the-running-app) and
[the second](../README.md#change-a-shared-page-while-it-is-open). This page says how they work.

## The runtime is built once

[runtime.py](runtime.py) builds SwiftUIWeb, the implementation of SwiftUI that draws the app, into a
page without an app. That takes a few minutes, once for all apps and until the pinned version
changes. It has every optional part of the runtime, every framework in `FRAMEWORKS`
([build.py](../build.py)) and all of Swift's libraries, so that no app and no edit needs another
build. It is optimized for size, and the app is not.

A computer does not have to build it if Tether has published this version for its kind.
[ready.json](ready.json) says which version that is, where it is and the SHA-256 of each file. A file
with another checksum is not used, and a computer that cannot download it builds the runtime itself,
as it does with `TETHER_PREVIEW_BUILD_RUNTIME=1`. Any change to the runtime makes another version.
To publish that one, run the workflow
[tether-preview-runtime.yml](../../../../.github/workflows/tether-preview-runtime.yml) with `publish`
and put what its summary shows in `ready.json`. Until then it is built on each computer again.
`build.py runtime` gets the runtime without an app.

An app is then only its own code, which [engine.py](engine.py) compiles into a WebAssembly module for
that page. Its Swift packages are another module, which [library.py](library.py) makes and the page
loads before the app. Each target of a package is compiled once and kept in `hot/packages` of the
cache for every app that uses the same source.

## What an edit becomes

[plan.py](plan.py) reads the source with the compiler's own parser and compares the declarations
with the ones the app runs. Then the engine compiles as little as it can.

| The edit | What is compiled | What the app keeps |
|---|---|---|
| Bodies of functions and computed properties, new functions and types | Only those, as `@_dynamicReplacement` | Everything |
| Anything else in Swift: stored properties, enum cases, the `App`, removed code | The files it affects, linked as the app's module again | State, as described below |
| Bodies of functions and computed properties, in a package of the app's own repository | Only those, in the same patch | Everything |
| Anything else in a package | The files of that package, and the app | Nothing. The app is opened again |
| Assets and other resources | Nothing. The page gets a new list of them | Everything |
| Anything in an app with an application delegate, a `main.swift` or a UIKit start, unless a patch is enough | The files it affects | Nothing. The app is opened again |

A patch that does not compile is tried as a whole module, whose errors are the ones that are shown.
The app that runs is not touched until there is code for it.

An app that stopped is opened again with the next edit. Everything is loaded before the app starts,
so this also works for an app that stops as it opens.

## How code gets into a running app

1. The app is compiled with `-enable-implicit-dynamic` and `-enable-private-imports`, so a function
   can be replaced from another module. The runtime exports every symbol. It is built from a copy of
   the pinned SwiftUIWeb with the [patch](../swiftui-web.patch) that `build` applies too, with the
   changes listed in `RUNTIME_CHANGES` and with [HotReload.swift](HotReload.swift),
   [HotPreviews.swift](HotPreviews.swift), [HotCode.swift](HotCode.swift) and
   [HotAssets.swift](HotAssets.swift).
2. `wasm-ld` links each module at an address after everything the page has already.
   [hot.js](hot.js) keeps that memory and that part of the function table free. A relocatable
   (`-shared`) module does not work: the linker writes Swift's relative pointers wrong there. Each
   module has a stack of its own.
3. The app is a list of at most five parts: its assets, its packages, the latest whole module, the
   patch after it, and a table of [where its lines are now](#how-a-view-knows-its-line). A page that
   opens later loads them all, and one that is open loads the new ones.

Where the parts come from depends on where the app runs:

- In Live mode, [watch.py](watch.py) serves them on loopback, and [follow.py](../../follow.py) in
  Tether Preview hands them to the page of each open simulator, which starts them with
  `window.tetherHot`.
- In browser mode and with `--direct`, the app runs in a frame of the visitor's tab.
  [followEdits.ts](../../../../Packages/TetherRemote/Web/src/preview/followEdits.ts) asks Tether
  Preview for the parts and posts them to the frame.
- A shared page does the same, but no server answers it. [share.py](share.py) writes the parts as
  files, and later ones as documents for the database of a Claude Artifact.
  [hosted.js](../hosted.js) reads both and takes the newer one. Only the Artifact's owner can write
  there, and the code runs in a frame that has no access to the page around it.

## How state moves to a whole version

The new module has types of its own, with the names of the old ones. HotReload.swift takes the old
values apart before the new `App` starts and puts them together again as the new types: `@State`,
`@StateObject`, stored properties of the `App`, globals and statics, pushed screens and scroll
positions. Fields and enum cases are matched by name, and an object that is shared stays shared.

These start over:

- a property whose declaration was edited, and one whose first value comes from something edited
- a value that the new type cannot hold, or that holds a function
- weak references, until the app sets them again

## How a preview opens without the app

The compiler makes a type for every `#Preview`, and the type has no name that other code could use.
It also writes a record of each conformance, so [HotPreviews.swift](HotPreviews.swift) goes through
the records of the app's module and takes the types that conform to the protocol of previews. A
`PreviewProvider` is registered by a line that plan.py adds, which has its file and line.

A preview runs as the content of an `App` of its own. It takes the place of the running one in the
same way as a new version does, or it is opened first, and then nothing of the app's own start runs.
In an app with an application delegate, a `main.swift` or a UIKit start, the page is opened again for
each change between the app and a preview.

The pictures of the **Previews** tab come from one more copy of the app, which nobody sees. It opens
one preview after the other and is closed when no picture was asked for in half a minute. It is
given the size, appearance, text size and language of each picture, so that the app on the device
keeps its own.

## How a view knows its line

The compiler passes every view in a `@ViewBuilder` through a function called `buildExpression`. Each
module of the app gets one of its own, which the compiler prefers to SwiftUI's. Its arguments have
the file and line of the call as their default values. [HotCode.swift](HotCode.swift) notes them with the
type of the view. The runtime then makes its nodes for those views, in the same order, and each node
takes the first note that fits its type. A view that was handed to another one, such as the content of
a card, is found by comparing its value with what was noted where the card is used.

A line is the one that was compiled. Since then an edit can have moved it, even one that compiles
nothing, such as a comment. So the engine keeps the text that each running module was made from,
compares it with the source, and gives the page a table of how far the lines in each file have moved.
A patch has the lines of the source at the time of the edit.

After an edit, another view can be where the selected one was, and it can even look the same. So the
table also gives each line a mark, which it keeps while edits move or change it. A selected view is the one
with the same mark at the same point. If it has moved away, or the edit leaves open which line became
which, nothing is selected any more.

A view that an app returns from a plain function or property, without a `@ViewBuilder`, has no line of
its own. The place where it is used is found instead.

## Limits

- Generic types, and types inside a private type, keep their values only while patches are enough.
- Memory of replaced code is not given back. When the space kept for it is used up, the app is
  opened again.
- A change to a type that most files use, such as the app's model, compiles most files.
- The cache folder keeps the runtime in `hot/kit`, about 250 MB, and the state of each shared page in
  `hot/shares`.
