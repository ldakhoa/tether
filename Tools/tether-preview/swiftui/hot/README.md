# Load an edit into the running app

`build.py watch` keeps an app in [Tether Preview](../../README.md) current while its source is
edited. [The guide](../README.md#see-each-edit-in-the-running-app) says how to use it. This page says
how it works.

## What an edit becomes

[plan.py](plan.py) reads the source with the compiler's own parser and compares the declarations
with the ones the app runs. [engine.py](engine.py) then compiles as little as it can.

| The edit | What is compiled | What the app keeps |
|---|---|---|
| Bodies of functions and computed properties, new functions and types | Only those, as `@_dynamicReplacement` | Everything |
| Anything else in Swift: stored properties, enum cases, the `App`, removed code | The app's module again, not the runtime | State, as described below |
| Assets and other resources, a part of the runtime the app did not use, an app with an application delegate or `main.swift` | A new build | Nothing. The app restarts |

A patch that does not compile is tried as a whole module, whose errors are the ones that are shown.
The app that runs is not touched until there is code for it.

An app that stopped is opened again with the next edit. If it stops as it starts, no code can be
loaded into it. Tether Preview then asks for a new build, and the app restarts with the edit.

## How code gets into a running app

1. The first build has `-enable-implicit-dynamic` and `-enable-private-imports`, so a function can be
   replaced from another module. The linker exports every symbol. The build uses a copy of the
   pinned SwiftUIWeb with the changes listed in `RUNTIME_CHANGES` and with
   [HotReload.swift](HotReload.swift).
2. `wasm-ld` links each later module at an address after everything the page has already.
   [hot.js](hot.js) keeps that memory and that part of the function table free. A relocatable
   (`-shared`) module does not work: the linker writes Swift's relative pointers wrong there. A
   module gets a stack of its own for its start.
3. [watch.py](watch.py) serves the modules on loopback. [follow.py](../../follow.py) in Tether Preview
   reads them and hands them to each open simulator's page, where `window.tetherHot` starts them. A
   simulator that opens later gets the first build and at most two modules: the latest whole
   version and the patch after it.

## How state moves to a whole version

The new module has types of its own, with the names of the old ones. HotReload.swift takes the old
values apart before the new `App` starts and puts them together again as the new types: `@State`,
`@StateObject`, stored properties of the `App`, globals and statics, pushed screens and scroll
positions. Fields and enum cases are matched by name, and an object that is shared stays shared.

These start over:

- a property whose declaration was edited, and one whose first value comes from something edited
- a value that the new type cannot hold, or that holds a function
- weak references, until the app sets them again

## Limits

- Generic types, and types inside a private type, keep their values only while patches are enough.
- Memory of replaced code is not given back. When the space kept for it is used up, the app is
  built again and restarts.
- The first build of each app takes about 1.3 GB in the cache folder, under `hot/apps`. Delete an
  app's folder there when you are done with it.
