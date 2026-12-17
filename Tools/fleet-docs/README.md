# Fleet documentation

Use Node.js 22. From this directory, run `npm ci` and `npm run dev`. Open the address
VitePress prints under `/fleet/docs/`. Edit the Markdown in `../../docs/`; the files in
`pages/` include those guides without copying their contents.

Run `npm run build` to generate `.vitepress/dist/`. To assemble the website locally with
the Fleet guides, set `TETHER_FLEET_DOCS_DIST` to the absolute path of that directory:

```sh
TETHER_FLEET_DOCS_DIST="$PWD/.vitepress/dist" "$HOME/code/play/tethercli-space/build.sh"
```

This builds the static assets only. It doesn't deploy them. Use the same variable on
subsequent website builds to include the guides.
