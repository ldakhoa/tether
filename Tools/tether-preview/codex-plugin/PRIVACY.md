# Tether Preview for Codex privacy policy

This policy covers the Tether Preview plugin in Codex Cloud. The plugin runs
on your Cloud computer. Tether has no server that receives your app, prompts,
screen images, keystrokes or review notes. It has no account system, analytics
or advertising. The Tether developer receives and retains none of this data
through the plugin.

## What the preview uses

- Codex reads the selected project and uses the Cloud SwiftUI compiler to build
  it. The compiler serves the app and its license notices on the Cloud computer.
  Tether reads that build, its name and identifier to show the right app.
- The Tether browser and renderer exchange screen images, visible labels,
  input and display settings on that computer. These may contain personal
  information you put in the app. Use sample data when possible. The preview
  connects over loopback. Anyone with access to the shared Cloud desktop can
  see the screen.
- If you request agent access, processes running as your user on that computer
  can inspect and operate the selected browser simulator through a private
  socket. Stopping the Tether server ends that connection.
- If you save a review for an agent, it can include your note, the marked area,
  a screenshot, recent preview events and timing information. Check the selected
  context before saving. The agent can read the saved file on the same computer.

## Where data stays and how to remove it

The server holds the app and display data in memory. Quit the simulated app to
discard its running state. Stop the preview and compiler runner to release both
services. The browser tab uses session storage for simulator names, selections
and build identifiers. Close the tab and clear its site data to remove them.

Saved review files, downloaded captures, recordings, compiler output and the
plugin's runtime cache can outlast the preview. They remain until you delete
the files or the Cloud environment removes them. The runtime cache contains
Tether code and browser assets. It does not contain the app project. Ask Codex
to identify the files created for the preview before removing them.

The directory package includes the Tether runtime. If you use the source
marketplace instead, setup downloads Tether and build dependencies from GitHub
and the npm registry. Those services can receive ordinary download information
such as the computer's network address and the requested package versions.
Setup does not send them your app.

OpenAI operates the Cloud computer, compiler, chat and Desktop. Their processing
and retention of project files, messages and images are governed by your account
and workspace settings and the applicable [OpenAI privacy terms](https://openai.com/policies/privacy-policy/).
Deleting a preview file does not delete a copy already included in a chat.

For questions, use [Tether support](https://github.com/ldakhoa/tether/issues).
Issues are public. Leave out private code, screenshots and personal information.
