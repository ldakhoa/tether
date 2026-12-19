# Review instructions

Tether drives people's own devices and is published in full, history included. Failure in this
repository means one of these, and each is always Important:

- Something private is published: a secret, a real name, email address, team or device
  identifier, an absolute path, or a picture or capture of a real device.
- Tether acts on a device, simulator or emulator the user did not choose, or runs a tool that
  asks for approval without that approval.
- A Debug build reads or writes what belongs to a release build (preferences, folders, socket,
  Keychain items), which happens when an identifier is hard-coded instead of taken from
  `TetherIdentity` or `AppIdentity`.

How to review:

- A claim about behavior needs a file and a line as evidence.
- If a bug is part of a pattern, say so, so every case gets fixed.
- When a feature or tool changes, check that it still works everywhere it is reached from: the Mac
  app, the browser page, the standalone host (`tether serve`) and the `tether` command. One that
  works in one place and was forgotten in another is the most common miss.
- When a tool or what a kind of device can do changes, check the agent skill
  (`Core/crates/tether-cli/skill/tether/`), the table in `docs/devices.md` and the README's
  feature list in the same change.
- Code adapted from another project needs a license GPL-3.0 allows and a `NOTICE` entry.
- Skip lockfiles, generated code (the UniFFI bindings, the Xcode projects), and anything CI
  already checks: Rust formatting, Clippy and the Rust tests.
- Style and naming are a Nit. Report five of those at most.
