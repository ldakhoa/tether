# Contributing to Tether

Tether is young and changes quickly. The most useful contributions right now are problems
reported with enough detail to reproduce, and small changes that do one thing.

## Reporting a problem

- Search the [issues](../../issues) first, and add to an existing one when it is the same problem.
- Say what kind of device it was (an iOS simulator, a real iPhone or iPad, an Android emulator),
  its OS version, your macOS and Xcode versions, and the steps that led to the problem.
- Attach a diagnostics export when you can: Help ▸ Export Diagnostics… in the app. It scrubs
  names, paths and device identifiers.
- Do not post screenshots, logs or network captures of a real device that show personal data.

Check [What works where](README.md#what-works-where) before reporting something missing: real
devices and Android emulators cover less than simulators, on purpose for now.

## Building

[Building from source](README.md#building-from-source) in the README has the commands. A Debug
build is named "Tether Debug" and keeps its own preferences, folders and socket, so it runs beside
a release build without touching it.

## Sending a change

Open a pull request against `main`. Before you do:

- Run the checks in [CLAUDE.md](CLAUDE.md#building-and-checking) for the parts you touched: the
  Rust workspace's tests, clippy and formatting, the Swift packages' tests, and the app's tests.
  Warnings are errors.
- Follow [Writing code](CLAUDE.md#writing-code): the Mac and iOS apps use system controls,
  materials, text styles and SF Symbols, and comments and names are written for a reader from
  outside the project.
- When a change adds a feature, give it a line in the README's feature list and describe how it
  works in the guide for its area under [`docs/`](docs). When it changes what a kind of device can
  do, update the table in [docs/devices.md](docs/devices.md), and the README's shorter "What works
  where" table if the short answer changes. Update
  [the agent skill](Core/crates/tether-cli/skill/tether) when a tool changes.
- Write the commit subject as a sentence about what the product now does, such as "Show the
  inspector's filters as a pop-up button when segments don't fit", with a body in the same style.
- Keep personal data out: no real names, email addresses, team identifiers, host names, device
  identifiers or absolute paths. Tests and fixtures use made-up ones (`Test iPhone`,
  `/Users/someone`, `example.com`, `192.0.2.4`), and published pictures come from the app's demo
  mode.
- Code adapted from another project needs a license that allows its use under the GNU General
  Public License, version 3, and an entry in a `NOTICE` file beside it (see
  [Packages/TetherSimulator/NOTICE](Packages/TetherSimulator/NOTICE)).

## License

Tether is licensed under the [GNU General Public License, version 3](LICENSE). By sending a change
you agree that it is released under that license. You also agree that the maintainer may
distribute builds containing it through Apple's App Store and TestFlight, whose terms add
conditions the license does not have; the companion app in `iOS/` is distributed that way.
