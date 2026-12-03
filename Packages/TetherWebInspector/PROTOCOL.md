# The simulator web inspector protocol, as observed

Notes for building on `TetherWebInspector`. Observed on iOS 26.3 simulators (iPhone 17, Xcode 27.2
host) and written from that traffic and the public description of the WebKit Inspector protocol.
Captured, scrubbed messages are in `Tests/TetherWebInspectorTests/Fixtures/`.

## Finding the service

Each booted simulator runs its own `webinspectord_sim`, listening on a Unix socket inside the
simulator's launchd directory (`/private/tmp/com.apple.launchd.<random>/com.apple.webinspectord_sim.socket`).
The simulator's launchd publishes the path as `RWI_LISTEN_SOCKET`:

    xcrun simctl getenv <udid> RWI_LISTEN_SOCKET

It fails for a simulator that is not booted. Any number of clients may connect at once; each
names itself with its own connection id. Nothing about the device changes by connecting.

## Framing

Each message, both ways: a 4-byte big-endian length, then a binary property list (`bplist00`):

    { "__selector": "_rpc_<name>:", "__argument": { WIR…Key: value, … } }

Values are strings, integers, booleans, data and dictionaries. Inspector protocol messages travel
as JSON text in a data value.

## Client → service

| Selector | Arguments | Effect |
|---|---|---|
| `_rpc_reportIdentifier:` | `WIRConnectionIdentifierKey` (a UUID the client picks) | Introduces the client. |
| `_rpc_getConnectedApplications:` | connection id | Asks for the application list again. |
| `_rpc_forwardGetListing:` | connection id, `WIRApplicationIdentifierKey` | Asks one application for its pages. |
| `_rpc_forwardSocketSetup:` | connection id, application id, `WIRPageIdentifierKey` (integer), `WIRSenderKey` (a UUID naming this session), `WIRAutomaticallyPause` (false) | Attaches to a page. |
| `_rpc_forwardSocketData:` | the same four ids, `WIRSocketDataKey` (data: one JSON message) | Sends an inspector protocol message. |
| `_rpc_forwardDidClose:` | the same four ids | Detaches. |
| `_rpc_forwardIndicateWebView:` | connection, application, page, `WIRIndicateEnabledKey` | Highlights the web view on the device. |

## Service → client

- After `_rpc_reportIdentifier:`, unasked: `_rpc_reportCurrentState:` (`WIRAutomationAvailabilityKey`),
  `_rpc_reportConnectedApplicationList:` and `_rpc_reportConnectedDriverList:` (empty). The
  simulator does **not** send `_rpc_reportSetup:`, which other services do.
- `_rpc_reportConnectedApplicationList:` — `WIRApplicationDictionaryKey`: id → application:
  `WIRApplicationIdentifierKey` (`PID:<pid>`), `WIRApplicationBundleIdentifierKey`,
  `WIRApplicationNameKey`, `WIRIsApplicationProxyKey` (bool), `WIRIsApplicationActiveKey`
  (**integer**: 0 background, 1 active, 2 frontmost), `WIRIsApplicationReadyKey`,
  `WIRAutomationAvailabilityKey`, `WIRApplicationIconKey` (PNG data, ~4 KB; ignore it).
  System daemons that host JavaScript contexts (`com.apple.fitcored`, `com.apple.amsengagementd`,
  `process-PromotedContentJetService`) are always listed, in the background, with no pages.
  Web content processes connect on their own as `process-com.apple.WebKit.WebContent`, not as
  proxies, and list no pages: pages are listed by the app (Safari, or the app owning the web view).
- `_rpc_applicationConnected:` / `_rpc_applicationUpdated:` — one application's dictionary, as above.
  `_rpc_applicationDisconnected:` — when the process exits.
- `_rpc_applicationSentListing:` — `WIRApplicationIdentifierKey`, `WIRListingKey`: page id (as a
  string) → page: `WIRPageIdentifierKey` (integer), `WIRTitleKey`, `WIRURLKey`, `WIRTypeKey`,
  `WIRHostApplicationIdentifierKey` (the app itself), `WIROverrideNameKey`, and
  `WIRConnectionIdentifierKey` while some client is attached. Sent in reply to
  `_rpc_forwardGetListing:` and unasked whenever pages change, to every client. Safari tabs and
  app web views are `WIRTypeWebPage`; others are `WIRTypeJavaScript`, `WIRTypeServiceWorker`,
  `WIRTypeAutomation`, `WIRTypeITML`, and the older `WIRTypeWeb`.
- `_rpc_applicationSentData:` — `WIRApplicationIdentifierKey`, `WIRDestinationKey` (the session's
  sender id), `WIRMessageDataKey` (data: JSON) and `WIRMessageDataTypeKey`:
  `WIRMessageDataTypeFull`, or `WIRMessageDataTypeChunk` for the parts of a large message ending
  with `WIRMessageDataTypeFinalChunk`; join the parts' data in order.

## Inspector protocol inside a `WIRTypeWebPage` page

The page does not take commands itself. On attach it announces targets:

    {"method":"Target.targetCreated","params":{"targetInfo":{"targetId":"page-30","type":"page"}}}
    {"method":"Target.targetCreated","params":{"targetInfo":{"targetId":"frame-8589934593","type":"frame"}}}

Commands go to the `page` target wrapped, each with its own id (outer and inner ids are separate):

    {"id":4,"method":"Target.sendMessageToTarget",
     "params":{"targetId":"page-30","message":"{\"id\":3,\"method\":\"Runtime.evaluate\",\"params\":{…}}"}}

The wrapper is answered at once with `{"result":{},"id":4}` (or an error); the real reply and every
event of the target come wrapped:

    {"method":"Target.dispatchMessageFromTarget","params":{"targetId":"page-30","message":"{\"result\":…,\"id\":3}"}}

A navigation that changes the web content process announces a provisional target
(`isProvisional: true`), then `Target.didCommitProvisionalTarget {oldTargetId, newTargetId}` and
`Target.targetDestroyed`; commands must then go to the new target, and domains (Console) must be
enabled again. Same-origin navigations in the check kept the same target. A target created with
`isPaused: true` waits for `Target.resume`.

Commands used here, all verified live unless noted:

- `Runtime.evaluate {expression, returnByValue: true, objectGroup}` → `{result: {type, subtype?, value?, description?}, wasThrown}`.
  A thrown exception is a normal reply with `wasThrown: true`.
- `DOM.getDocument {depth?}` → `{root: node}`. Asking again resets the page's node ids, so ask
  once per document (`DOM.documentUpdated` says when to ask again).
- `DOM.querySelectorAll {nodeId, selector}` → `{nodeIds}`; `DOM.getOuterHTML {nodeId}`;
  `DOM.getAttributes {nodeId}` → flat `[name, value, …]`.
- There is no `DOM.getBoxModel` in WebKit. Rectangles come from
  `DOM.resolveNode {nodeId, objectGroup}` → `{object: {objectId}}`, then
  `Runtime.callFunctionOn {objectId, functionDeclaration, returnByValue: true}` calling
  `getBoundingClientRect()`, then `Runtime.releaseObjectGroup`.
- `Console.enable` → replays the messages the page logged since the last main-frame navigation
  while an inspector had been attached before, then `Console.messageAdded {message: {source,
  level, text, type, url, line, column, repeatCount, timestamp, parameters?}}` as they come.
  Messages logged at page load before any inspector attached were not replayed.
  `Console.messagesCleared {reason: "main-frame-navigation"}` follows each navigation.
- `Page.navigate {url}` and `Page.reload {ignoreCache}` reply before the load; poll
  `document.readyState` and `location.href` to wait for it. On the iOS 27.0 simulator the page
  target answers `Page.navigate` with `'Page.navigate' was not found` (-32601); the client then
  sets `location.href` (or calls `location.reload()`) with `Runtime.evaluate`, which works the same.

## Inspectability

- Safari's pages are always listed on a simulator.
- An app's `WKWebView` is listed only with `isInspectable = true` (iOS 16.4 and later). Without it,
  the app still connects (it appears in the application list, frontmost) but lists no pages, so
  "connected, no pages" is the signal for a non-inspectable app.

## Where a page sits on screen

`getBoundingClientRect()` is in CSS pixels relative to the layout viewport; `visualViewport`
gives the pinch-zoomed part on screen. With the web view's frame on screen in points, the
mapping is linear (`WebScreenMapping`): one CSS pixel is `frame.width / visualViewport.width`
points. The page cannot tell where its web view is:

- In the fixture app, the web view's frame (published by the app) maps `#target` exactly onto the
  red box found in a screenshot (CSS 40,200 → screen 40,322 under a 60-point header).
- In Safari on iPhone 17 (portrait, toolbar at the bottom), the page starts at y = 62 (the status
  bar), `innerHeight` 714, and the floating toolbar overlaps the bottom; CSS y 200 drew at screen
  y 262. That offset depends on the device, the orientation, Safari's address bar position and
  whether the bars have collapsed after scrolling, so a tool should take the web view's frame from
  the accessibility tree (Safari's web area element) rather than assume it.

## A simulator crash worth knowing

On the iOS 26.3 simulator (this Mac, Xcode 27.2), web content processes sometimes crash in
JavaScriptCore while resolving a concatenated ("rope") string: `JSC::JSRopeString::resolveToBuffer`
called from the console (`FrameConsoleClient::messageWithTypeAndLevel`, a page's `console.log('a' + b)`),
from the inspector (`Inspector::jsToInspectorValue`, returning an evaluated string by value, and
inside `DOM.resolveNode` while wrapping the node), from page script (a property read in a setter)
and, in another session's simulator, from `String.prototype.trim`. It hit Safari and app web views,
about four page loads in ten on fresh simulators, and none in four runs on iOS 27.0. After it, the
page stays listed (title empty, or the URL turning to `about:blank` once attached) and every
command to it goes unanswered, which the client reports as `pageNotAnswering`. Reopening the page
(a new web content process) recovers; `Fixture/live-check.sh` does that and repeats the step. Crash reports are in
`~/Library/Logs/DiagnosticReports/com.apple.WebKit.WebContent-*.ips`.
