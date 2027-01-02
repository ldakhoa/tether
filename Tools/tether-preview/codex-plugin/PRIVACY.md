# Tether Preview for Codex and your data

Read the [privacy policy](https://tethercli.space/preview/privacy.html) and
[terms of service](https://tethercli.space/preview/terms.html) for the
plugin with hosted layout tools.

The Cloud computer builds the app. Opening it does not send its
layout to the hosted service. The optional layout tools receive the display
choice, hinge angles or numeric control bounds and an optional minimum size.
Those numbers can reveal how your app is arranged. The service also receives
normal HTTPS and protocol information. It needs no project, screenshots,
messages, labels, device identifiers or Tether account.

The plugin asks before reading the selected browser simulator and before
sharing measurements. You can decline, keep measurements on the preview
computer or supply hypothetical numbers instead. The separate bundled
skills-only package has no hosted layout tools.

## What the preview uses

- Codex reads the selected project. Tether's SwiftUI compiler builds it on the
  Cloud computer and reads its files again when they change. If that compiler
  cannot be installed, Codex uses the built-in one. The compiler serves the app and its license notices on the Cloud computer.
  Tether reads that build, its name and identifier to show the right app.
- The SwiftUI runner stays on the Cloud computer's loopback interface.
  With an owner-only link, OpenAI delivers the Tether page, the compiled app
  and its notices to your signed-in browser. By default the app runs in a
  sandboxed frame in the tab. Tether handles taps and animation there without
  sending input or screen images to the preview server.
- In Live mode the app runs on the Cloud computer. If you explicitly use
  Live over an owner-only link, screen images, visible labels, input and
  display settings travel between the Cloud computer and your browser.
  Ask for Desktop only to keep the viewer on loopback. Anyone with access
  to the shared Cloud desktop can see a preview open there. Use sample data.
- If you request agent access, processes running as your user on that computer
  can inspect and operate the selected browser simulator through a private
  socket. Stopping the Tether server ends that connection.
- If you save a review for an agent, it can include your note, the marked area,
  a screenshot, recent preview events and timing information. Check the selected
  context before saving. The agent can read the saved file on the same computer.

## Where data stays and how to remove it

The server holds the compiled build in memory. Compiled code of the app is also in
the plugin's cache folder on the Cloud computer. Quit the simulated app to
discard its running state. Stop the preview and compiler runner to release both
services. The browser tab uses session storage for simulator names, selections
and build identifiers. Close the tab and clear its site data to remove them.

Saved review files, downloaded captures, recordings, compiler output and the
plugin's runtime cache can outlast the preview. They remain until you delete
the files or the Cloud environment removes them. The runtime cache contains
Tether code, browser assets, the SwiftUI runtime and code compiled from the app.
Swift and its WebAssembly SDK are installed in the home folder. Ask Codex
to identify the files created for the preview before removing them.

The source marketplace and default ZIP download Tether, its SwiftUI runtime and dependencies
from GitHub and the npm registry, and Swift from download.swift.org and www.swift.org. Those services can receive ordinary download information
such as the computer's network address and the requested package versions.
Setup does not send them your app. The bundled ZIP includes its runtime.

OpenAI operates the Cloud computer, compiler, chat and Desktop. Their processing
and retention of project files, messages and images are governed by your account
and workspace settings and the applicable [OpenAI privacy terms](https://openai.com/policies/privacy-policy/).
Deleting a preview file does not delete a copy already included in a chat.

For questions, use [Tether support](https://github.com/ldakhoa/tether/issues).
Issues are public. Leave out private code, screenshots and personal information.
