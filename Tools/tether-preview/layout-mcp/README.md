# Tether Preview layout tools

Ask how a layout fits an iPhone, iPad or folding iPhone Duo in
[Tether Preview](../README.md#run-swiftui-in-codex-cloud). Both tools run
without an app, compiler or signed-in Tether account.

| Tool | What it checks |
| --- | --- |
| `get_tether_viewports` | Logical app sizes, orientations and the active Duo display after each hinge angle |
| `check_tether_layout` | Clipping, visible overlaps, and an optional minimum control width and height |

## Compare a layout

On iPhone Duo, a button 80 units wide at x 420 fits the inner screen.
The cover is only 466 units wide. To ask about a fixed button, call
`check_tether_layout` with this input.

```json
{
  "viewport": "duo-both",
  "rects": [{ "x": 420, "y": 14, "width": 80, "height": 44 }]
}
```

On the cover, 34 units extend beyond the right edge. Moving the button left to
x 386 makes it fit. To check the proposed change, supply `coverRects` with the
same controls in the same order and the adjusted cover positions. Coordinates
are relative to the top left of the upright app. Browser zoom does not change
them. The result numbers controls starting at 1.

Use the [measurement guide](../codex-plugin/skills/preview/references/layout.md)
for bounds from a running app. The local reader requires permission to inspect
one selected simulator. Ask separately before sending observed geometry.
Only visible controls can be measured. A clipped frame can conceal missing content.

## Where the tools run

The [plugin](../codex-plugin/.mcp.json) connects to a stateless Worker over
Streamable HTTP at `https://tethercli.space/mcp`. It accepts JSON POST requests
up to 32 KiB. Tool arguments are limited to the fields in the [schemas](layout.mjs).
The Worker has no database, app connection or device control. It uses the same
[display profiles](../codex-plugin/skills/preview/scripts/profiles.json) as the
local reader. See [privacy](https://tethercli.space/preview/privacy.html).

## Run the tests

Use Node.js 22.18 or newer. Run these commands from this directory.

```sh
npm ci --ignore-scripts --no-audit --no-fund
npm test
npm run check:worker
npm run dev:local
```

`make test-preview-layout` at the root of the checkout runs the first three.

The tests compare the six viewports and both starting displays at every
whole hinge angle against Tether's browser code. The Worker build check
runs locally. The last command starts a development server on `127.0.0.1:8794`.

In a second terminal in the same directory, run `npm run test:mcp`. This
connects an MCP client, lists the two tools, exercises the example layouts
and checks that invalid requests are rejected. Stop the server with Ctrl+C.
To check the deployed endpoint explicitly, use `npm run test:mcp -- --live`.
That command sends only public examples and skips the invalid request cases.

[Local development](wrangler.jsonc) and the [hosted endpoint](wrangler.mcp.jsonc)
have separate configurations. The hosted route matches only `/mcp`.
Packaging the plugin does not deploy the Worker.
