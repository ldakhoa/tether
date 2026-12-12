# Inspecting views and web pages

## View Inspector

Device ▸ Inspect Views… shows the app in front taken apart layer by layer, in perspective 3D or
flat 2D, with an outline and a searchable property inspector. Close a branch to combine its
contents on one canvas plane, drawn by the app as one picture when it can, or double-click it there
to open it. Hold Option over another view to measure its distances from the selected one, and
right-click a view to focus on it, hide it from the canvas or copy its class name or text.

What it shows depends on the app and the device:

- On iPhone and iPad simulators it shows the real views of any app Tether relaunches for
  inspection (Relaunch to Inspect), with no SDK in the app: UIKit views with their Auto Layout
  constraints, and the hosting views and drawing layers of SwiftUI screens.
- An app that includes [LookinServer](https://github.com/QMUI/LookinServer) is read through it.
- For an app it hasn't relaunched, the window asks first and can show the app's accessibility
  elements instead. System apps, other simulators, Android emulators and real devices Tether
  can control show accessibility elements too, each drawn with its part of the screen.

Agents and scripts read and change the live UIKit views of an app that includes LookinServer
(`tether views tree --depth 4`).

### In the browser page

The [browser page](remote.md#the-browser-page) has it too (More Actions ▸ Inspect Views…),
read-only: apps that include LookinServer in 3D or 2D with their outline and properties, and
accessibility elements cut from a screenshot for any other app or device, with the same choice of
levels, hidden views and clipped content. Its canvas follows the outline as the Mac's does (a
closed branch is one picture, a double-click opens it or focuses on it), holding Option measures
from the selected view to the one under the pointer, and a secondary click focuses on a view,
hides it from the canvas or copies its class name or text.

## Web Inspector

Device ▸ Inspect Web Views… opens the Web Views window, which lists the Safari pages and
inspectable web views of an iPhone or iPad simulator by app, and opens Safari's own Web Inspector
on any of them in a Tether window. The inspector's element picker works on the mirror: move over
the device's screen to highlight the element under the pointer, and click to select it. A web view
inside an app is listed when the app sets `isInspectable`.

Agents have the same pages through the web view tools: finding an element by CSS selector or
screen point, and reading a page's HTML and console.
