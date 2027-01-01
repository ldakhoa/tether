# Tether's window on Linux

`tether-window` lists the iOS simulators that [`tether-linux-daemon`](../Core/crates/tether-linux-host)
finds, shows their screens and passes on clicks, swipes and keys. How to build and use it is in
[The Linux window](../docs/standalone.md#the-linux-window). Most of what Tether does on Linux is in the
browser page, which the same host serves.

It is a Cargo workspace of its own, because nothing in [`Core/`](../Core) needs its libraries. It
draws with [Rune](https://github.com/anomalyco/rune), which has had no release yet, so `Cargo.toml`
pins one commit of it.

The window holds no device logic. It asks the host for everything through the same tools that
agents use, over the same socket:

| File | What it holds |
| --- | --- |
| `host.rs` | Finds the host, starts it when none answers, and carries calls to it |
| `work.rs` | The threads that ask for the screen and send actions, so that the window never waits |
| `window.rs` | What the window knows, and what clicks, drags, the wheel and keys do |
| `view.rs`, `theme.rs` | The sidebar, the screen, the inspector, and their colours and icons |

On Linux, `make linux-window` builds the window and its host, and tests and lints the window.
