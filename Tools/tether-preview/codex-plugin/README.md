# Tether Preview for Codex

[Open a SwiftUI app](../README.md#run-swiftui-in-codex-cloud) · [How the preview runs](../ARCHITECTURE.md) · [Privacy](PRIVACY.md)

**Tether Preview** builds the project's SwiftUI app on a Codex Cloud computer.
Open the owner-only link to run the app inside Tether in your browser.
Taps, scrolling and animation stay in the tab. Use Live on Cloud Desktop
for the 3D folding toolbar, recording or local inspection.
It also offers two optional, read-only [layout tools](../layout-mcp/README.md)
for simulator dimensions, folding, clipping, overlap and target sizes.
The separate **Tether** plugin controls paired devices.

For an app preview, choose a Cloud computer with the SwiftUI preview compiler,
Python 3.10+ and either an owner-only HTTP preview or Desktop. Live also
needs Playwright and Chromium. On first use, the [setup helper](skills/preview/scripts/prepare.py)
checks out a fixed GitHub revision, verifies and applies the included browser
mode patch, and builds Tether outside the app with a frozen lockfile.
This needs Git, Make, Node.js 22.18+, pnpm or npm and access to GitHub and
the npm registry.
With npm alone, the helper uses pnpm 10.33.0 through npm exec.

A layout question using proposed numbers needs only the MCP service.
For measurements from your own app, see [what is shared](PRIVACY.md)
and [how to measure both displays](skills/preview/references/layout.md).

## Test in a workspace

A workspace admin can [import the GitHub marketplace](https://learn.chatgpt.com/docs/enterprise/plugin-management).
Use `https://github.com/ldakhoa/tether` as the source, leave **Path** empty
and select a reviewed commit containing the [marketplace](../../../.agents/plugins/marketplace.json).
Review both entries and make **Tether Preview** available to the intended testers.
Members install it in **Plugins** and use a Cloud chat in that workspace.

For local development, run these commands at the repository root with a fresh
Codex profile. This checks discovery and installation on this computer only.

```sh
export CODEX_HOME="$(mktemp -d)"
codex plugin marketplace add "$PWD"
codex plugin add tether-preview@tether
codex plugin list --marketplace tether
```

## Package the plugin

Run these commands from the Tether repository root. Both leave the account
and directory unchanged.

```sh
python3 -B Tools/tether-preview/package_codex.py
python3 -B -m unittest discover -s Tools/tether-preview -p test_codex.py
```

`build/tether-preview-codex.zip` contains the skill, layout tools declaration,
icon, license and metadata. It uses the same source setup as the marketplace.
It includes no compiler, project, user credentials or session data. The
[hosted instructions](skills/preview/references/hosted.md) cover Cloud
computers that load skill files through a provider.

For a workspace without GitHub or registry access, package the standalone
skills-only variant on a computer that can build the preview.

```sh
make test-web-preview
python3 -B Tools/tether-preview/package_codex.py --bundled
```

`build/tether-preview-codex-bundled.zip` includes the browser and Python
server. It has no remote layout tools. Both variants need the Cloud SwiftUI
compiler to preview a SwiftUI project. Choose one variant per workspace.

When changing the preview revision, update the [setup pin](skills/preview/scripts/prepare.py),
[skill](skills/preview/SKILL.md) and [display profiles](skills/preview/scripts/profiles.json)
together. Remove the browser mode patch and its setup step once the pin includes it.
Run the [layout tests](../layout-mcp/README.md#run-the-tests) and rebuild the
archive. Check the publisher, support and policy links against
the [plugin guidelines](https://developers.openai.com/plugins/plugin-guidelines).
Before submitting, check that the [hosted policy](https://tethercli.space/preview/privacy.html)
and [preview notes](PRIVACY.md) cover both the owner-only link and Desktop.
Changes to the public plugin's skills or metadata require a new version.
Upload the ZIP to the existing Tether Preview listing for
[directory review and publication](https://developers.openai.com/plugins/deploy/submission).

## Check the installed skill

Open a Cloud project containing [Rounds.swift](../Rounds.swift) and ask
**“Preview my app in Tether.”** Follow **Open in Tether** while signed in as
the Cloud environment owner. If the link is missing or access is denied, use
**Desktop → Take over** in the same chat. Check that the app appears
inside Tether with the device sidebar and inspector. Tap **Add point**, then
**Save round**. Choose **Fold**, add a point on the cover and choose **Unfold**.
In Live use **Partially Open**, **Closed** and **Open** on the bottom toolbar.
Both the first saved round and the current score should show 1. Ask for a
change and check the new build in **Info**.
A missing compiler should produce an explanation and leave the last working
preview open.
