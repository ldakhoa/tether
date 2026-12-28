# Fleet documentation

Use Node.js 22.18 or later and pnpm. From this directory, run
`pnpm install --frozen-lockfile` and `pnpm run dev`. Open the address
VitePress prints under `/fleet/docs/`. Edit the Markdown in `../../docs/`; the files in
`pages/` include those guides without copying their contents.

Keep the development server on this computer: do not pass `--host`. VitePress 1 runs on Vite 5,
whose development server has known flaws that someone on the same network could use, and no
stable VitePress runs on a newer Vite yet. The built site holds none of that code.

The Architecture section includes the [engineering handbook](../../docs/fleet-architecture.md)
and its five chapters. VitePress renders their Mermaid blocks as SVG at build time.
The diagram viewer in `.vitepress/theme/FleetDiagram.vue` fits the preview to the article.
Select **Show full** or the image to open it, use **+** and **−** to zoom, and choose
**Fit** to see the whole diagram again. **Close** or Escape returns to the article.
For a new chapter, add its include in `pages/` and its entry in `.vitepress/config.mjs`,
with the description search engines show.

Run `pnpm run build` to generate `.vitepress/dist/`. From the repository root,
`make fleet-docs` installs the locked dependencies and builds the same site.
To assemble the website locally with
the Fleet guides, set `TETHER_FLEET_DOCS_DIST` to the absolute path of that directory:

```sh
TETHER_FLEET_DOCS_DIST="$PWD/.vitepress/dist" /path/to/tethercli-space/build.sh
```

This builds the static assets only. It doesn't deploy them. Use the same variable on
subsequent website builds to include the guides.
