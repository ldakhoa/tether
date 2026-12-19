# TetherTheme

TetherTheme gives Tether selectable colour themes: the default **System** theme (macOS's own
colours, nothing changes), 29 built-in colour themes (27 from the bundled palette catalogue and 2
Rosé Pine themes), and themes a person imports. This file is for anyone
who adds a window, a view or a theme: how a window gets its theme, which colour tokens exist, what
goes wrong, and the theme file format. The catalogue is compiled in
(`BuiltinPalettes.generated.swift`), so there are no resources to bundle.

## One store, every window

The app makes one `ThemeStore` and applies it to every window it opens:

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
            SettingsView().environment(model).tetherTheme(themes)   // its Appearance pane is ThemeSettingsView(store: themes)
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

`ThemeSettingsView(store: themes)` is the Appearance pane in Settings. It sizes from 360 pt wide
upward.

## Using tokens in views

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

## Materials and glass

- **Glass (`glassEffect`, toolbars, the floating sidebar on macOS 26)** is left to the system. It
  refracts what is behind it, and `.tetherTheme` paints the window background, so glass picks up the
  theme's colours by itself. Do not put opaque token colours on glass: the floating `MirrorToolbar`
  and `NoticeBanner` keep `.glassEffect` and only switch their foreground styles to tokens.
- **Sidebar**: `themedSidebar()` keeps the list's translucent background for themes with
  translucent windows and lays a 45 % wash of `sidebarBackground` under it, so it still reads as a
  sidebar. Palettes marked `opaqueWindows` in the catalogue (Linear, Matrix, Notion, OG, Proof,
  Raycast, Vercel) get `opaqueSidebar` and a solid `sidebarBackground`.
- **Materials** (`.regularMaterial` and friends) are fine on top of themed backgrounds for the
  same reason as glass.

## Pitfalls

- **`Color.accentColor` and the `AccentColor` asset.** The asset only reaches AppKit controls when
  the user's system accent is Multicolor, and it is not the theme accent. Use `.theme.accent`. The
  System theme reads the asset (`NSColor(named: "AccentColor")`). Do not change the asset per
  theme: it is per app, not per window.
- **Window-wide tint colours push-button titles.** With `.tint` on a whole window, bordered push
  buttons and pop-up values draw their titles in the accent. The app avoids that: it passes
  `tintsControls: false` and applies `.tint(theme.color(.accent))` to the controls that should
  carry the accent.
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
- **List selection** in a `.sidebar` list is drawn by AppKit in the system accent, which ignores the
  theme. Give each selectable row `.themedSelection(isSelected)`: with any theme but System it turns
  AppKit's highlight off for that table and draws the browser page's selection, a rounded
  `pressedFill` with the row drawn as any other. Secondary text on it uses
  `theme.secondaryTextOnSelection` (read `\.isThemedSelection`).
- **Toolbar toggles** (`.toggleStyle(.button)`) draw their "on" state in the system accent unless
  they carry `.tint(ThemeStyle(.accent))`.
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
python3 Packages/TetherTheme/Scripts/generate-builtin-palettes.py path/to/palettes.json
Packages/TetherTheme/Scripts/screenshots.sh   # writes Packages/TetherTheme/Screenshots/ (ignored by git)
swift run --package-path Packages/TetherTheme tether-theme-demo --list
```

The browser page (`Packages/TetherRemote/Web`) offers the same built-in themes from a generated
copy, `src/lib/themes.generated.ts`: every palette theme resolved by `ThemeDeriver` in each
appearance it has. `WebThemeExportTests` fails when that copy is out of date; rewrite it with

```sh
(cd Packages/TetherTheme && TETHER_WRITE_WEB_THEMES=1 swift test --filter WebThemeExportTests)
```

The generator embeds a palette catalogue (the "Palette JSON" shape above) as a Swift string
literal; `screenshots.sh` photographs the demo's settings pane and mock window under several themes.
