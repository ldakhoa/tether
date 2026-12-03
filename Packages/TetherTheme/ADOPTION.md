# Adopting TetherTheme

TetherTheme adds selectable colour themes to Tether: the default **System** theme (macOS's own
colours, nothing changes), 27 palette themes, and user-imported themes. This guide is for the change
that wires it into the app; nothing under `App/` uses it yet.

## 1. Add the package

In `Project.swift`, add `.package(path: "Packages/TetherTheme")` and the `TetherTheme` product to the
app target (and to `TetherInspector` if its views should use tokens directly; it needs nothing else).
The catalogue is compiled in (`BuiltinPalettes.generated.swift`), so there are no resources to bundle.

## 2. One store, every window

```swift
@main
struct TetherApp: App {
    @State private var themes = ThemeStore()          // UserDefaults.standard

    var body: some Scene {
        Window("Tether", id: WindowID.main) {
            MainView().environment(model).tetherTheme(themes)
        }
        WindowGroup("Device", id: WindowID.device, for: DeviceID.self) { $id in
            DeviceWindowView(deviceID: id!).environment(model).tetherTheme(themes)
        }
        Settings {
            SettingsView().environment(model).tetherTheme(themes)   // add a tab with ThemeSettingsView(store: themes)
        }
        MenuBarExtra { MenuBarContent().tetherTheme(themes, tintsControls: false) } label: { … }
    }
}
```

`.tetherTheme(_:)` does four things for the window it is applied to:

| What | How |
| --- | --- |
| `\.theme` environment value | `ResolvedTheme` for the window's current appearance |
| Appearance (Match System / Light / Dark, or the only one a single-appearance theme has) | `NSWindow.appearance`, through an AppKit bridge view |
| Window background, including under the title bar and toolbar | `containerBackground(for: .window)` plus `NSWindow.backgroundColor` and a transparent title bar; restored when System is chosen again |
| Accent | `.tint(accent)` (skipped for System, see pitfalls) |

Also call `themes.applyAppAppearance()` at launch and in `.onChange(of: themes.forcedScheme)` so
alerts, menus, `ApprovalPanel` (an `NSPanel`) and anything not built from SwiftUI follow the forced
appearance.

For a Settings tab: `ThemeSettingsView(store: themes).tabItem { Label("Appearance", systemImage: "paintpalette") }`.
It sizes from 360 pt wide upward.

## 3. Using tokens in views

```swift
Text(device.subtitle).foregroundStyle(.theme.secondaryText)
Rectangle().fill(.theme.canvasBackground)
Circle().fill(.theme(.success))
@Environment(\.theme) private var theme           // theme.color(.accent), theme.nsColor(.separator)
Button("Install") {}.buttonStyle(.themeProminent)  // accent fill with onAccent text
List { … }.listStyle(.sidebar).themedSidebar()
Form { … }.formStyle(.grouped).themedBackground()  // hides the scroll background, paints windowBackground
```

With the System theme every token is a dynamic system colour, so code converted to tokens looks
exactly as before until the user picks another theme.

## Tokens

| Token | Use | System theme value |
| --- | --- | --- |
| `windowBackground` | Detail pane, inspector, settings | `windowBackgroundColor` |
| `sidebarBackground` | Source list | clear (system material) |
| `elevatedBackground` | Cards, grouped rows, wells | `controlBackgroundColor` |
| `canvasBackground` | Behind the mirrored device | `underPageBackgroundColor` |
| `primaryText` | Body text, titles | `labelColor` |
| `secondaryText` | Subtitles, captions | `secondaryLabelColor` |
| `tertiaryText` | Placeholders, hints, disabled | `tertiaryLabelColor` |
| `separator` | Hairlines | `separatorColor` |
| `strongSeparator` | Visible borders, dashed drop zones | `gridColor` |
| `accent` | Icons, switches, focus, filled buttons | the `AccentColor` asset, else the system accent |
| `accentText` | Accent used as text (links, active labels) | same as `accent` |
| `onAccent` | Text on an `accent` fill | white |
| `selection` | Selected row or card background | `unemphasizedSelectedContentBackgroundColor` |
| `controlFill` / `hoverFill` / `pressedFill` | Chips, wells; row hover and press | tertiary / quaternary / secondary system fill |
| `success` / `warning` / `error` | Status | `systemGreen` / `systemOrange` / `systemRed` |

## Mapping today's colours

What the app and `TetherInspector` use now (read from `App/Sources/Views/` and
`Packages/TetherInspector/Sources/`), and what to replace it with:

| Today | Where (examples) | Token |
| --- | --- | --- |
| `.foregroundStyle(.secondary)` (≈55 uses), `Color.secondary` | everywhere | `.theme.secondaryText` |
| `.foregroundStyle(.primary)`, `.primary` | DeviceSidebar, InspectorView | `.theme.primaryText` |
| `.foregroundStyle(.tertiary)`, `.quaternary` as text | InspectorView, ReportsTab | `.theme.tertiaryText` |
| `Color.tetherAccent`, `.tint(Color.tetherAccent)` | MirrorToolbar:20, SettingsView:46/144, TypeTextSheet:47, CreateSimulatorSheet:58, InspectorView:322/337, DeviceSidebar:239 | `.theme.accent` (`.tint(theme.color(.accent))` on the same controls) |
| `Color.accentColor` | AppsTab:245–250 (drop target) | `.theme.accent` for the stroke and text; the 0.08 wash → `.theme.selection` |
| `.foregroundStyle(.tint)` | | `.theme.accentText` |
| `.green`, `.orange`, `.red`, `.pink`, `DeviceState.indicatorColor` | NoticeBanner, InspectorView, MenuBarContent, log levels | `.theme.success` / `.warning` / `.error` |
| `.background(.background)`, `.background.opacity(0.6)` | InspectorCard, demo | `.theme.windowBackground` |
| `.background(.background.secondary, …)` | ReportsTab | `.theme.elevatedBackground` |
| `.background(.fill.tertiary, …)`, `.fill(.fill.tertiary)`, `.quaternary.opacity(…)` | InspectorCard, BuildTab | `.theme.controlFill` |
| `.fill.quaternary` | | `.theme.hoverFill` |
| `AnyShapeStyle(.selection)` | DeviceSidebar:219 | `.theme.selection` |
| `.primary.opacity(0.14)` (selected toolbar tab) | MainView `InspectorTabButton` | `.theme.pressedFill` |
| `Color.secondary.opacity(0.75)` dashed line, `.primary.opacity(0.07)` glow | ConnectDeviceView:24/29 | `.theme.strongSeparator`; glow → `.theme.primaryText.opacity(0.07)` |
| `Color(red: 0.85, green: 0.22, blue: 0.86)` | one-off | leave, or `.theme.accent` |
| `.listStyle(.sidebar)` | DeviceSidebar:62 | add `.themedSidebar()` |
| `.listStyle(.inset)`, `.plain`, `.scrollContentBackground(.hidden)` | InspectorView:557, LogSection:94, TypeTextSheet:22 | add `.themedBackground()` (or `.elevatedBackground`) |
| Mirror canvas background | MirrorView / DeviceDetailView | `.theme.canvasBackground` |
| `NSColor` in `MirrorNSView` touch dot, `DeviceFrameLayers` | device chrome | keep: they draw the device, not the UI |

## Materials and glass

- **Glass (`glassEffect`, toolbars, the floating sidebar on macOS 26)** is left to the system. It
  refracts what is behind it, and `.tetherTheme` paints the window background, so glass picks up the
  theme's colours by itself. Do not put opaque token colours on glass: the floating `MirrorToolbar`
  and `NoticeBanner` keep `.glassEffect` and only switch their foreground styles to tokens.
- **Sidebar**: `themedSidebar()` keeps the list's translucent background for themes with
  translucent windows and lays a 45 % wash of `sidebarBackground` under it, so it still reads as a
  sidebar. Palettes marked `opaqueWindows` in the catalogue (Linear, Matrix, Notion, OG, Proof,
  Raycast, Vercel) get `opaqueSidebar` and a solid `sidebarBackground`.
- **Materials** (`.regularMaterial` and friends) are not used in the app today; if added, they are
  fine on top of themed backgrounds for the same reason as glass.

## Pitfalls

- **`Color.accentColor` and the `AccentColor` asset.** The asset only reaches AppKit controls when
  the user's system accent is Multicolor, and it is not the theme accent. Use `.theme.accent`. The
  System theme reads the asset (`NSColor(named: "AccentColor")`), so `Color.tetherAccent` can be
  deleted once callers use the token. Do not change the asset per theme: it is per app, not per window.
- **Window-wide tint colours push-button titles.** The app's `tetherAccent` comment is right: with
  `.tint` on a whole window, bordered push buttons and pop-up values draw their titles in the accent
  (visible in `Screenshots/window-*.png`: "Launch", "Cupertino"). If that is unwanted, pass
  `tintsControls: false` and keep applying `.tint(theme.color(.accent))` to the controls that should
  carry it, as the app does today.
- **`.borderedProminent` always draws white text.** On light accents (Rosé Pine, Catppuccin dark,
  Ayu, Oscurange) that fails contrast. Use `.buttonStyle(.themeProminent)`, which uses `onAccent`.
- **Switches** (`Toggle` with the switch style) are AppKit controls. In the demo they did not show the
  accent, but the demo app is never active, so this was not verified in an active window; check in
  the app and add `.tint` on the toggle if needed.
- **AppKit views** (`MirrorNSView`, `ApprovalPanel`, NSTableView-backed lists) do not read SwiftUI's
  environment. Pass `theme.nsColor(_:)` in through the representable's `update` method, and set
  `panel.appearance = theme.nsAppearance` for panels the app creates itself.
- **`preferredColorScheme`** is not used: it does not reliably return to "follow system" on macOS
  after being forced. The bridge sets `NSWindow.appearance` (nil to follow the system) instead.
- **List selection** in a `.sidebar` list is drawn by AppKit in the system's selection colour. Rows
  that draw their own selection (DeviceSidebar:219) should use `.theme.selection`.
- **Single-appearance themes** (Ayu, Dracula, Lobster, Material, Matrix, Monokai, Night Owl, Nord,
  OG, Oscurange, Sentry, Temple, Tokyo Night: dark only; Proof: light only) force their appearance
  while selected. `ThemeSettingsView` disables the appearance control and says why.

## Theme files

Export writes, and import reads, this JSON (UTF-8, at most 64 KB):

```json
{
  "format": "tether-theme",
  "version": 1,
  "id": "harbour",
  "name": "Harbour",
  "light": { "accent": "#1d6fb8", "ink": "#1c2430", "surface": "#f6f8fa" },
  "dark": {
    "accent": "#6cb6ff", "ink": "#e6edf3", "surface": "#0f1720",
    "success": "#3fb950", "warning": "#d29922", "error": "#f85149",
    "opaqueSidebar": true,
    "variantName": "Night",
    "tokens": { "selection": "#203040" }
  }
}
```

| Field | Required | Rules |
| --- | --- | --- |
| `format`, `version` | yes | `"tether-theme"`, `1` |
| `name` | yes | 1–60 characters |
| `id` | no | lowercase letters, digits, hyphens, ≤ 64; default: the name as a slug |
| `light`, `dark` | at least one | an object as below |
| `accent`, `ink`, `surface` | yes | opaque `#rrggbb` or `#rgb`; `surface` must belong to the set it is in (OKLCH L ≥ 0.6 for light); ink on surface ≥ 3:1 |
| `success`, `warning`, `error` | no | opaque colours; derived from fixed OKLCH hues if absent |
| `opaqueSidebar` | no | boolean, default false |
| `variantName` | no | shown in Settings, e.g. "Dawn" |
| `tokens` | no | token name → colour, overrides the derived value (text, accent and status overrides are still raised to the contrast targets) |

Unknown top-level keys are ignored. Errors name the field (`“dark.accent” is “blue”, which isn’t a
colour…`).

**Palette JSON** in the shape of the bundled catalogue is also accepted: `{"light": {"accent", "ink",
"surface", "semanticColors": {"diffAdded", "diffRemoved"}, "palette": {"green", "red", "yellow", …},
"opaqueWindows"}, "dark": {…}}`, or a single such variant object. The name comes from `name`/`label`
or the file name. No separate share-string format was found for it, so only the JSON is accepted.

Importing a theme whose id matches a built-in theme gives it a new id (`nord-2`); one that matches a
custom theme replaces it, so re-importing an edited file updates it. Custom themes are stored in
`UserDefaults` under `theme.customThemes` in the same format; the selection is `theme.selectedID`
and the appearance `theme.appearance`.

## Derivation and contrast

A palette gives accent, ink and surface (plus optional status colours); `ThemeDeriver` derives the
rest in OKLCH, moving only lightness so hue survives. Contrast targets (WCAG 2 ratios), all met by
every built-in theme and enforced by `ContrastTests`:

- `primaryText` ≥ 7:1 on window, sidebar and elevated; ≥ 4.5:1 on `selection` and on each fill.
- `secondaryText`, `accentText` ≥ 4.5:1; `tertiaryText` ≥ 3:1.
- `accent`, `success`, `warning`, `error` ≥ 3:1 (non-text UI); `onAccent` ≥ 4.5:1 on `accent`.
- Separators and fills are decorative and have no target.

## Regenerating the catalogue and screenshots

```sh
python3 Packages/TetherTheme/Scripts/generate-builtin-palettes.py   # from .reference/themes/codex-builtin.json
Packages/TetherTheme/Scripts/screenshots.sh                         # writes Packages/TetherTheme/Screenshots/
swift run --package-path Packages/TetherTheme tether-theme-demo --list
```
