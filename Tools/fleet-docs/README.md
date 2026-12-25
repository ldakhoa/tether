# Fleet documentation

Use Node.js 22. From this directory, run `npm ci` and `npm run dev`. Open the address
VitePress prints under `/fleet/docs/`. Edit the Markdown in `../../docs/`; the files in
`pages/` include those guides without copying their contents.

The Architecture section includes the [engineering handbook](../../docs/fleet-architecture.md)
and its five chapters. VitePress renders their Mermaid blocks as SVG at build time.
The diagram viewer in `.vitepress/theme/FleetDiagram.vue` fits the preview to the article.
Select **Show full** or the image to open it, use **+** and **−** to zoom, and choose
**Fit** to see the whole diagram again. **Close** or Escape returns to the article.
For a new chapter, add its include in `pages/` and its entry in `.vitepress/config.mjs`,
with the description search engines show.

Run `npm run build` to generate `.vitepress/dist/`. To assemble the website locally with
the Fleet guides, set `TETHER_FLEET_DOCS_DIST` to the absolute path of that directory:

```sh
TETHER_FLEET_DOCS_DIST="$PWD/.vitepress/dist" /path/to/tethercli-space/build.sh
```

This builds the static assets only. It doesn't deploy them. Use the same variable on
subsequent website builds to include the guides.
