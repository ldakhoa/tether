# Swap edited SwiftUI code into the running preview (prototype)

```sh
Tools/tether-preview/swiftui/hot/hot.py path/to/Sources --port 4100
```

Open `http://127.0.0.1:4100/?device=phone` and save a Swift file. The app shows the edit without
starting over: the screen it is on, its `@State`, its models and the text being typed all stay. A
compile error is shown over the app, which keeps running. Set up the compiler as
[the preview's README](../README.md) says. This is not part of `tether-preview` yet.

## How it works

1. The first build compiles the app with `-enable-implicit-dynamic` and `-enable-private-imports`,
   so each function can be replaced at run time from another module. The linker exports every
   symbol. A copy of SwiftUIWeb gets `@_typeEraser(AnyView)` on `View`, as Apple's SwiftUI has, so
   a `body` can return another type later, and [HotReload.swift](HotReload.swift), which evaluates
   every mounted view again.
2. On save, [hot.py](hot.py) parses the source, finds the declarations that differ from the first
   build and writes them as `@_dynamicReplacement` extensions. `swiftc` compiles only those.
3. `wasm-ld` links them at an address after the app's own memory and table, which
   [client.js](client.js) keeps free. Swift's relative pointers rule out a relocatable
   (`-shared`) module: the linker writes absolute addresses for them.
4. The page instantiates the module with the app's memory, function table and exports. The
   module's constructor registers its types and replacements with the Swift runtime.

Each module holds every change since the first build, so a page opened later needs only the latest.

## Limits

- An edit to the `App` itself, or to a type whose storage it holds, builds the app again and
  restarts it. So does a new enum case, a global, or a changed initializer in an extension, where
  the edit reaches one of those.
- A view that gains or loses a stored property is replaced by a new type, so that view's own state
  starts over. So does the state of a view type added since the first build, on each later save.
- Memory for a replaced module is not given back. After about 200 saves the
  app is built again and restarts.
- Views in a `UIHostingController` are not evaluated again.
- It needs a server on this computer. An exported page can't fetch new code.
