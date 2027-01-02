# The view probe and its protocol

Tether reads the live view hierarchy of an app on an iOS simulator through its own view probe, a
small library (`Probe/Sources`) that it inserts into the app when it launches it. The app needs no
SDK and is not changed on disk. This document describes how the probe is loaded and found, and the
protocol it speaks on its socket. `ViewProbeClient` in this package is the Mac side.

## Typing mode

For [direct typing](../../docs/remote.md#direct-unicode-typing), the host sets
`TETHER_VIEWPROBE_TYPING_HOST` to its PID and uses a separate private `tether-typing`
socket directory without discovery files. Both ends check the peer PID. The client
checks the simulator UDID, process ID, bundle ID, protocol version and `typingOnly: true`
in `hello` before sending text. The typing host accepts `insertText` for the selection
and `replaceText` for the entire field. Both take a `text` string of up to 256 KiB in
UTF-8. Only replacements accept an empty string. The inspector rejects typing methods.
An older typing host rejects the unknown method. The client never retries with an insertion.

When automatic typing or form fill selects the typing helper for a replacement, the host
first sends `prepareReplacement` with a fresh `focus` UUID and the `web` flag, without text.
Only `ready` permits the host to continue. After its final checks the host sends
`replaceFocusedText` with the same UUID, the flag and the text. The app checks the original
window and first responder before editing. Flutter also checks the client, and WebKit
checks the same DOM element in the isolated content world. A new check supersedes the
previous one. A matching request consumes the UUID even if the delegate refuses.
No field value or field identifier is returned.

The host reports a connection or handshake failure before sending an edit as
`helperUnavailable`. Only the host can make this determination. A reply with this status after
dispatch counts as `unknown`. A helper that cannot find an editable field can return `unavailable`.

An optional boolean `web` defaults to false. When true and the first responder belongs
to a WKWebView, a fixed script in an isolated content world receives text as an argument.
It checks the top document URL, focus and editability, dispatches a cancelable
`beforeinput` and checks the resulting value after insertion. A replacement selects the entire
value before the event. An empty replacement announces a deletion. A refusal restores the
previous selection only while the same field, value and prepared selection remain active.
The socket worker waits
up to 1.5 seconds for the callback. A timeout gives `unknown` and cannot undo an edit.

The app checks the active window, first responder and UIKit edit permission on the main
thread. It compares values locally and returns only a status. A changed value gives
`changed`, replacing an identical selection gives `identical`, and no visible change
otherwise gives `unchanged`. Other outcomes are `refused`, `unsupported`, `unavailable`
and `unknown`. A lost reply after dispatch is treated as unknown and never retried.

For a Flutter text input view, the helper uses the active Flutter client and
`UITextInput` selection. It checks the client, focus and value after 200 ms to
allow Dart input formatters to finish. Changing clients gives `unknown`.
Neither the client identifier nor field contents leave the app.

## Loading

The probe is a dynamic library for the iOS Simulator (`TetherViewProbe.dylib`, arm64 and x86_64),
built by `Scripts/build-view-probe.sh`. Tether launches the app with `simctl launch`, which passes
every variable prefixed `SIMCTL_CHILD_` to the app without the prefix. The app gets three:

| Variable | Value |
| --- | --- |
| `DYLD_INSERT_LIBRARIES` | The library's path, after any library already inserted (the virtual camera's, say). |
| `TETHER_VIEWPROBE_DIR` | The folder the probe makes its socket in. |
| `TETHER_VIEWPROBE_BUNDLE_ID` | The app's bundle id. |

`ViewProbeClient.launchEnvironment(for:bundleIdentifier:library:merging:)` returns them, unprefixed.

The probe does nothing unless both of its variables are set and the process's bundle id equals
`TETHER_VIEWPROBE_BUNDLE_ID`: a helper process that inherits the environment stays untouched, and
so does an app launched any other way (from the Home Screen, from Xcode). It also stays inert if
the folder is not a real directory owned by the user with no permissions for anyone else.

Injection works only in the simulator. A device runs only signed code and ignores
`DYLD_INSERT_LIBRARIES`.

An app that is already running must be relaunched to load the probe (`simctl launch
--terminate-running-process`). Each launch is a new process with its own socket.

## Finding a probe

Simulator apps are processes of the Mac and see its file system, so the probe listens on a Unix
socket the Mac side can reach directly:

    <root>/<device>/<pid>.sock     the socket, mode 0600
    <root>/<device>/<pid>.json     what the app is, written before the socket appears

- `<root>` is `tether-viewprobe` in the user's temporary folder (`/var/folders/…/T/`), mode 0700.
- `<device>` is the first 8 hex digits of the SHA-256 of the simulator's UDID in upper case, mode
  0700. A short name keeps socket paths well under the 104 bytes a Unix socket address holds; the
  client refuses a folder whose longest socket path (`99999.sock`) would not fit.
- `<pid>` is the app's process id, so one probe serves one process and a relaunch gets a fresh
  socket.

The info file is JSON:

```json
{"processID": 23432, "bundleIdentifier": "com.example.app", "name": "Example", "version": "1.2",
 "build": "45", "simulatorUDID": "00000000-0000-0000-0000-00000000A001", "osVersion": "Version 27.0 (…)",
 "deviceModel": "iPhone18,1", "protocol": {"min": 1, "max": 1}, "startedAt": 1765000000}
```

It lets Tether list an app even while iOS has it suspended and nothing answers on the socket.

The probe deletes both files when the app exits normally. A process that is killed leaves them
behind: the client deletes the files of any `<pid>` that is no longer running (`kill(pid, 0)`) and
ignores an info file that names another process id or another simulator.

## Security

- Only the user who launched the app can connect. The folders are 0700 and the socket 0600, and
  the probe checks each peer with `getpeereid` and closes connections from any other user.
- The probe never reads the text of a secure text field (a password field) or of anything inside
  one: no `text`, no accessibility label, nothing in details. Images are drawn as the app draws
  them, so a secure field shows its dots; a group image (`layerImage` with `sublayers`) leaves out
  what a secure field holds altogether.
- It sends what is on screen and the app's view structure, nothing else: no files, no defaults,
  no network.
- Requests over 1 MiB are refused. At most 4 connections are served at once; a connection idle
  for 5 minutes is closed.

## Frames

Both directions use the same frame:

    u32  body length N, big-endian: the bytes after this field
    u32  JSON length J, big-endian, J <= N - 4
    J    bytes of UTF-8 JSON, one object
    N-4-J bytes of attachment: PNG data for images, empty otherwise

The client caps a response at 64 MiB by default and closes the connection when a frame announces
more. A frame may arrive in any number of pieces, and one read may hold several frames.

A request is `{"id": <number>, "method": <string>, "params": <object>}`. Ids are chosen by the
client and need not be consecutive; several requests may be in flight on one connection, and the
probe answers them in order.

A response is `{"id": <the request's id>, "result": <object>}` or
`{"id": <id>, "error": {"code": <string>, "message": <sentence>}}`. An error with id 0 is about
the connection as a whole (too many connections, a broken frame); the probe closes the connection
after it.

## Handshake

The first request on a connection must be `hello`; any other gets `handshakeRequired`.

```json
{"id": 1, "method": "hello", "params": {"protocol": {"min": 1, "max": 1}, "client": "tether"}}
```

The probe picks the highest version both sides speak:

```json
{"id": 1, "result": {"protocol": 1, "supported": {"min": 1, "max": 1},
  "processID": 23432, "bundleIdentifier": "com.example.app", "name": "Example", "version": "1.2",
  "build": "45", "simulatorUDID": "…", "osVersion": "…", "deviceModel": "iPhone18,1",
  "state": "active", "screen": {"width": 402, "height": 874, "scale": 3}}}
```

`state` is the app's `UIApplication.State` (`active`, `inactive`, `background`), or `busy` when the
main thread did not answer within a quarter of a second; the hello answers either way. When the
ranges do not overlap the probe answers `versionMismatch` with its own range in `supported` and
closes the connection.

This document describes version 1.

## Methods

All UIKit work runs on the app's main thread. A request waits at most 5 seconds for it and then
fails with `mainThreadBusy`; work the request gave up on is skipped. Encoding PNG happens off the
main thread.

### hierarchy

Params: `maxNodes` (default 10000, at most 50000), `maxDepth` (default 200, at most 400).

```json
{"state": "active", "screen": {…}, "nodeCount": 123, "truncated": false, "windows": [<node>, …]}
```

`windows` lists every window of every connected scene, back to front (by window level, then in the
order UIKit keeps them). `truncated` is true when a limit stopped the walk.

The tree follows the layer tree: each node's children are its layer's sublayers, back to front.
A sublayer that is a view's own layer becomes that view's node (`"kind": "view"`); any other
sublayer becomes a layer node (`"kind": "layer"`), such as a gradient an app added, or a layer
SwiftUI draws text into.

A node:

| Key | Meaning |
| --- | --- |
| `id` | The view's id, or the layer's for a layer node. Stable while the object lives; never reused while the app runs. |
| `layerID` | The node's layer (for `layerImage`). |
| `kind` | `view` or `layer`. |
| `className`, `classChain` | The runtime class and its superclasses, nearest first. |
| `displayName` | A readable form of a Swift runtime name (`_TtGC7SwiftUI14_UIHostingViewV7Example11ContentView_` reads `_UIHostingView<ContentView>`); absent when the class name is already readable or the reader does not understand it. |
| `frame` | `[x, y, width, height]` in the parent node's coordinate space (its layer's bounds); the bounding box when transformed. A window's is in screen coordinates. |
| `bounds` | A scroll view's bounds origin is its content offset. |
| `transform` | The layer's 4×4 transform, 16 numbers row by row; absent when it is the identity. |
| `hidden`, `alpha`, `clipsToBounds` | For a layer node: `hidden`, `opacity`, `masksToBounds`. |
| `backgroundColor` | `[r, g, b, a]`, sRGB 0–1, resolved for the view's trait collection. |
| `viewController` | `{id, className, displayName?}` of the view controller whose view this is. |
| `text`, `placeholder` | What a person reads: a label's text, a button's title, a text field's or text view's text, a segmented control's titles joined by vertical bars. At most 300 characters. Never inside a secure field. |
| `secureTextEntry` | True for a secure text field. |
| `accessibilityIdentifier`, `accessibilityLabel` | The view's. |
| `swiftUI` | `hostingView`, `platformView` (SwiftUI's wrapper around a UIKit view) or `content`, for classes from SwiftUI. |
| `window` | For windows: `{isKey, level, sceneState, sceneTitle?}`. |
| `accessibilityElements` | For SwiftUI hosting views: `[{id, className, label?, identifier?, traits, frame}]`, `frame` in screen coordinates (see SwiftUI below). |
| `children` | Child nodes, back to front. |

Numbers that are not finite (NaN, infinities) are sent as `null`.

To place a node on screen, add its frame's origin to its parent's screen origin minus the parent's
bounds origin (`ViewProbeHierarchy.flattened()` does this).

### details

Params: `id`, a node's id (a view's or a layer's).

```json
{"id": 75, "layerID": 76, "kind": "view", "className": "UILabel", "classChain": […],
 "superviewID": 72, "groups": [{"title": "Label", "properties": [<property>, …]}, …],
 "layout": {…}}
```

A layer node has `superlayerID` instead of `superviewID`, and no `layout`.

Groups come most specific class first: Label, Button, Text Field, Text View, Control, Image View,
Stack View, Scroll View, then View, Layer and Accessibility for every view; a layer node has Layer
(and Text Layer for a `CATextLayer`). A property is `{"key", "title", "type", "value"}`, where
`value` may be `null`:

| `type` | `value` |
| --- | --- |
| `bool`, `number`, `string` | As JSON. |
| `color` | `[r, g, b, a]`. |
| `rect` | `[x, y, width, height]`. |
| `size`, `point` | `[width, height]`, `[x, y]`. |
| `insets` | `[top, left, bottom, right]`. |
| `enum` | The case's name, with its number in `raw`. |
| `font` | `{"name", "pointSize"}`. |
| `transform` | 16 numbers. |
| `object` | `{"id", "className", "displayName"?}`. |
| `objects` | A list of those. |

A client shows a type it does not know as text.

`layout`, for views:

| Key | Meaning |
| --- | --- |
| `translatesAutoresizingMaskIntoConstraints`, `autoresizingMask`, `hasAmbiguousLayout` | The view's. |
| `intrinsicContentSize` | `[width, height]`, `null` for a dimension without one. |
| `contentHugging`, `compressionResistance` | `{"horizontal", "vertical"}` priorities. |
| `alignmentRectInsets` | `[top, left, bottom, right]`. |
| `constraints` | Up to 500, see below. |

`constraints` is first `constraintsAffectingLayoutForAxis:` for both axes, merged, with
`"affectsLayout": true`; UIKit meant that call for debugging, and it names only what decides the
current frame. Then come the other active constraints, installed on the view or an ancestor, that
mention the view or one of its layout guides, with `"affectsLayout": false` (a satisfied
inequality, a lower-priority alternative). Each:

```json
{"id": 300, "className": "NSLayoutConstraint", "firstItem": <item>, "firstAttribute": "leading",
 "relation": "equal", "secondItem": <item or null>, "secondAttribute": "leading",
 "multiplier": 1, "constant": 16, "priority": 1000, "active": true, "identifier": "…",
 "axes": ["horizontal"], "affectsLayout": true}
```

An item is `{"id", "className", "displayName"?, "kind": "view" | "layoutGuide" | "other"}`, with
`accessibilityIdentifier` for views and `identifier`, `owningViewID` and `owningViewClassName` for
layout guides. `className` tells constraints UIKit makes itself:
`NSAutoresizingMaskLayoutConstraint` (from an autoresizing mask), `NSContentSizeLayoutConstraint`
(from an intrinsic size). `ViewProbeConstraint.readableDescription` prints one as
`self.trailing <= superview.trailing - 16 @750`.

### layerImage

Params: `id` (a layer id; a view's id also works), `maxPixels` (default 2048, 16–8192),
`sublayers` (default false).

Without `sublayers`, the layer drawn alone, without its sublayers. With `"sublayers": true`, a
group image: the layer with everything inside it, as the app draws it, covering the layer's
bounds. Either way at the screen's scale, lowered so the longer side fits `maxPixels`. Result
`{"format": "png", "width", "height", "scale"}` (pixels, and pixels per point), with the PNG as
the attachment, and `"sublayers": true` when the request asked for sublayers. A layer under half
a point wide or high fails with `nothingToDraw`.

A probe from before the flag ignores it and draws the layer alone, and its result has no
`sublayers` key. A client that asked for a group image and gets a result without that key should
treat group images as unavailable for that app and build them itself from each layer's own image.

The probe hides layers for the moment of drawing, inside a transaction with animations off, and
shows them again before the transaction ends, so nothing on screen changes: for the layer alone,
every sublayer; for a group, the sublayers of every secure text input (a password field) at or
inside the layer, so what was typed into one is never drawn (the field's own background and
border still are), and every sublayer when the layer itself is inside a secure text input. It
draws with `renderInContext:`, which does not draw everything the screen shows: backdrop and blur
effects, and some system-drawn content, come out empty or flat.

### screenshot

Params: `maxPixels` (default 4096, 16–8192). The app's windows, back to front, as the app draws
them (`drawViewHierarchyInRect:` while the app is active, `renderInContext:` otherwise). Same
result as `layerImage`.

## Errors

| Code | Meaning |
| --- | --- |
| `versionMismatch` | No common version; `supported` holds the probe's range. The connection closes. |
| `handshakeRequired` | A request before `hello`. |
| `unknownMethod` | The probe does not know the method. |
| `badRequest` | A request without an id or a method. |
| `badFrame` | A frame that does not parse (id 0; the connection closes). |
| `frameTooLarge` | A request over 1 MiB (id 0; the connection closes). |
| `objectNotFound` | No live object has the id: read the hierarchy again. |
| `nothingToDraw` | The layer has no area to draw. |
| `mainThreadBusy` | The main thread did not run the work within 5 seconds. |
| `tooManyConnections` | Already 4 connections (id 0; the connection closes). |
| `noApplication` | The process has no `UIApplication`. |
| `internal` | Anything else, with the reason in `message`. |

## When the app is in the background

iOS suspends an app a few seconds after it leaves the foreground. A suspended app does not answer:
connecting may still succeed (the kernel accepts into the listen queue), but requests time out,
and the client reports the app as not responding. When the app returns to the foreground it
answers again on the same socket. Requests the client gave up on are still queued in the socket;
the probe answers them into connections that have closed, which is harmless (it never raises
`SIGPIPE`).

A debugger that pauses the app has the same effect.

## SwiftUI

The probe uses public API only, so it sees SwiftUI as UIKit sees it:

- Hosting views (`_UIHostingView<Root>`), the UIKit views SwiftUI wraps (text fields, toggles,
  lists and their cells), and the layers SwiftUI draws into (`CGDrawingLayer` for text and shapes,
  `ImageLayer`, `GradientLayer`) all appear in the tree with their frames, and every one of them
  can be drawn with `layerImage`.
- SwiftUI's own view structure (`VStack`, modifiers, `@State`) is not visible: those values are
  not objects.
- Text drawn by SwiftUI is not in `text`: it is pixels in a layer. A `TextField`'s text and
  placeholder are, because SwiftUI uses a UIKit text field.
- SwiftUI's labels and `accessibilityIdentifier`s are visible through the hosting view's
  accessibility elements, but SwiftUI builds those only while an assistive client is active. In a
  simulator, turning on the simulator's application accessibility setting
  (`simctl spawn <udid> defaults write com.apple.Accessibility ApplicationAccessibilityEnabled
  -bool true`, then relaunching the app) makes them appear, with labels, identifiers and screen
  frames. Without it, `accessibilityElements` is empty.

## Limits

- The probe gives up a request after waiting 5 seconds for the main thread; the client times a
  request out after 10 seconds (images 20) and a hello after 2.
- Hierarchies stop at 10000 nodes by default; accessibility elements at 300 per hosting view.
- Text is cut at 300 characters in the hierarchy and 2000 in details; constraints at 500 per view.
