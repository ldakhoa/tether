# Demo screens

Pictures of Lakeside, the cabin-booking sample app in `Tools/LakesideDemo`, that the app shows on
its made-up devices in demo mode (`--demo`). Each device's mirror draws them instead of a test
pattern, so the screenshots in `App/Screenshots` show a real app.

- `lakeside-<screen>-<appearance>.heic` is the listing screen on one kind of device (`iphone`,
  `ipad`, `duo-cover`, `duo-inner`, `pixel`, `watch`), in light or dark appearance, in the device's
  portrait orientation (the Duo's inner screen as the app draws it, landscape). A
  `-landscape-` picture, when there is one, is shown while the device is turned sideways. The
  watch's picture is the top of the trip, the one screen its app has, in dark only: watchOS has
  one appearance.
- `lakeside-<screen>.json` describes the same screen: its size in points, its scale, and the
  accessibility elements on it (role, label, value, identifier, frame in points, traits). The
  demo's accessibility tree, VoiceOver stops, audit and View Inspector layers come from it.

`App/Sources/Composition/Lakeside*.swift` reads them; a screen without a picture shows the test
pattern.

`App/Scripts/import-demo-screens.py` makes both from screenshots of Lakeside taken on a simulator
or emulator made for it and what Tether's `describe_ui` returned for the same screen (for the
watch, the screenshot and the elements its UI tests keep). Its header says how the shots are
named.

## Photos

The listing's photos come from Unsplash, under the
[Unsplash License](https://unsplash.com/license):

- the cabin, by Luca Bravo: <https://unsplash.com/photos/zAjdgNXsMeg>
- the lake, by Pietro De Grandi: <https://unsplash.com/photos/T7K4aEPoGGk>
