# Tether Preview for Codex

[Open a SwiftUI app](../README.md#run-swiftui-in-codex-cloud) · [How the preview runs](../ARCHITECTURE.md) · [Privacy](PRIVACY.md)

**Tether Preview** is a skills-only plugin for Codex Cloud. It needs a Cloud
computer with the SwiftUI preview compiler, Desktop, Python 3.10 or newer,
Playwright and Chromium. It uses the project already open in the chat. It never
installs a native app. The separate **Tether** plugin controls paired devices.

## Test in a workspace

A workspace admin can [import the GitHub marketplace](https://learn.chatgpt.com/docs/enterprise/plugin-management).
Use `https://github.com/ldakhoa/tether` as the source, leave **Path** empty
and select a reviewed commit containing the [marketplace](../../../.agents/plugins/marketplace.json).
Review both entries and make **Tether Preview** available to the intended testers.
Members install it in **Plugins** and use a Cloud chat in that workspace.

That source installation needs access to GitHub and the npm registry on the
first run. The [helper](skills/preview/scripts/prepare.py) uses a pinned revision,
Git, Make, Node.js 22.18 or later, and pnpm or npm. It builds outside the app
repository. For computers that cannot reach GitHub, use the packaged plugin
once it is available in the workspace.

For local development, run these commands at the repository root with a fresh
Codex profile. This checks discovery and installation on this computer only.

```sh
export CODEX_HOME="$(mktemp -d)"
codex plugin marketplace add "$PWD"
codex plugin add tether-preview@tether
codex plugin list --marketplace tether
```

## Prepare a directory package

Run these commands from the Tether repository root. They create a local file
and leave publication and account settings alone.

```sh
make test-web-preview
python3 -B Tools/tether-preview/package_codex.py
```

The result is `build/tether-preview-codex.zip`. It contains the manifest, logo,
[skill](skills/preview/SKILL.md), helper and browser runtime. It excludes the
sample app, the user's project, the compiler and any running session. The
[hosted resource instructions](skills/preview/references/hosted.md) cover Cloud
computers that read installed skills through a provider.

Before a release, match the [plugin version](.codex-plugin/plugin.json) to the
release and update `REVISION` to a reviewed Tether commit with the same browser
and server. Rebuild the package. Check the publisher identity, support and privacy
information against the [plugin guidelines](https://developers.openai.com/plugins/plugin-guidelines).
The [public directory](https://developers.openai.com/plugins/deploy/submission)
requires an authorized upload, automated checks, submission for review and a
separate decision to publish after approval.

## Check the installed skill

Open a Cloud project containing [Rounds.swift](../Rounds.swift) and ask
**“Preview my app in Tether.”** In **Desktop**, check that the app appears
inside Tether with the device sidebar, inspector and bottom toolbar. Tap **Add
point**, then **Save round**. Choose **Partially Open**, then **Closed**. Add
a point on the cover and choose **Open**. Both the first saved round and the
current score should show 1. Ask for a change and check the new build in **Info**.
A missing compiler should produce an explanation and leave the last working
preview open.
