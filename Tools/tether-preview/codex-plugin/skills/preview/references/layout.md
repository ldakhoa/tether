# Check a Tether layout

Use the two read-only layout tools only for the requested Tether analysis.
They work without a running app for supplied numbers. They cannot operate
a device, load a project or see a screen. If unavailable, report that and
continue an ordinary preview if requested.

## Choose a tool

- Use `get_tether_viewports` for logical screen sizes or display transitions.
  Pass `device` as `iphone-duo`, `iphone` or `ipad`. For Duo, optionally send
  up to 24 whole `angles` from 0 to 180 and the previous `startDisplay`
  (`inner` or `cover`). The preceding display matters for intermediate angles.
- Use `check_tether_layout` to check clipping, overlap and a requested minimum
  dimension. Choose `duo-inner`, `duo-cover`, `duo-both`, `iphone-portrait`,
  `iphone-landscape`, `ipad-portrait` or `ipad-landscape`. Supply 1–16
  `rects` with only `x`, `y`, `width`, `height` in upright app units, top left
  origin. Do not use scaled browser or screenshot pixels. Set `minTarget`
  only when the caller chooses a minimum for both dimensions.
- With `duo-both`, pass `coverRects` for the same controls in inner order
  when available. Omitting them checks a **fixed position hypothesis**. It
  cannot establish what an app actually does on folding. Never invent bounds.

For example, a fixed button at x 420, y 14, size 80 × 44 can be checked with

```json
{"viewport":"duo-both","rects":[{"x":420,"y":14,"width":80,"height":44}]}
```

## Measure an existing preview only with permission

1. For measurements, get permission for local agent access to the selected
   browser simulator. This enables a private control socket for the session.
   Launch `--live --agent` on loopback and keep only its own socket path.
   Use the selected app in the visible Desktop tab. A private browser preview
   has independent app state. Use sample data when possible.
2. Verify the same build and screen state throughout. Open Duo. In an
   interactive terminal use the same `skill`, `XDG_CACHE_HOME` and Python as
   for launch. Set `socket` to the private path on that computer. Run

   ```sh
   python3 -I "$skill/scripts/measure.py" --socket "$socket" --display duo-both
   ```

   Wait for the inner measurement. Choose **Closed** on the bottom toolbar,
   let the cover settle, then press Enter in the measurement terminal. Return
   Duo to its original posture afterwards. The helper itself never folds it.
   Use `--display duo-inner` or `--display duo-cover` for a single measurement.
   For larger sets, select a group with `--indices 1 3 6`. Overlaps across
   separate groups will be missed. Optional `--min-target 44` sets a test
   threshold. It is not a certification.
3. The helper matches unique role and label pairs in memory on the Cloud
   computer. It prints only numbers and the viewport choice. If it cannot
   match reliably, inspect the displays separately. Never guess a pairing.
4. Before sending measurements from the app to the layout service, explain
   that it receives control positions, sizes, display choice and optional
   threshold. Obtain permission for this if the user has not already given it.
   If declined, keep the results local. Pass only the helper's JSON fields as
   tool arguments. Keep all paths, IDs, labels, values, code, screenshots,
   messages, review comments and device data out of tool arguments.

## Report the result

Report the display, coordinate basis and whether these are proposals or observed
visible frames. Use 1-based indices in the supplied order. A non-null
`fitOffset` moves a single box inside the viewport. A null value means it
must shrink. Confirm the fix against other boxes and rerun after reflow.
The tool reports the total visible overlaps and details for up to 16 pairs.

Visible frame measurements may already be clipped by the browser and can omit
offscreen elements. They cannot prove nothing is hidden, infer touch hit areas,
inspect pixels, certify accessibility or validate native iOS. Check the actual
preview for those limitations. Never describe a computed case as an observed
app run.
