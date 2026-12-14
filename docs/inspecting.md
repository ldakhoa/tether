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

## Visual review

Device ▸ Review Screen (⇧⌘A), or the pencil under the mirror, freezes the device's screen so you
can mark what an agent should change. Draw a rectangle, an arrow, a freehand line or a text
callout; with Snap to Elements on, a mark lands on the element under it and the note carries its
`@e…` ref, label and frame. Each note is numbered and is a bug, a change or a question. Choose what
goes with each note (the screenshot, a crop of the marked area, the elements, the last ten seconds
of network traffic, recent logs), then send the review, or copy it as a prompt to paste anywhere.

An agent can also ask: `request_review` (`tether review request "…"`) shows a banner over the
mirror and waits until you approve the screen, send notes or decline. The agent gets the notes as
text with the marked screenshot and the crops, saved in a folder of the review's own. It closes
each note with `resolve_note` (`tether review resolve`), which takes a fresh crop of the same area
so you can compare before and after, or marks it as needing you.

Saved reviews are listed in the inspector's Review tab, newest first, with how many notes are still
open; open one to see its notes, edit its annotations or delete it. The browser page has the same
Review tab and drawing tools, so `tether serve` without the Mac app answers review requests from a
paired browser, or from its own terminal when no browser is connected.

