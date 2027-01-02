---
name: tether-devices
description: Set up and use Tether, a Mac app that lets Claude see, tap, type on and debug iOS simulators, Android emulators and real iPhones, iPads and Android devices. Use when a task needs a mobile app to be run, looked at, tested or debugged on a device, or when the person asks to install or connect Tether.
---

# Working with devices through Tether

Tether is a Mac app that shows iOS simulators, Android emulators and real devices, and offers them to
agents as the tools of an MCP server named `tether`. This skill does not contain Tether: the person
installs it once on an Apple silicon Mac with macOS 26 or later.

## 1. Check that Tether is connected

Look for tools whose names end in `list_devices` and `describe_ui` and belong to a server named
`tether`. If you have them, go to section 3.

If you do not, see what is there before you suggest anything:

```sh
ls -d /Applications/Tether.app
command -v tether
claude mcp list
```

## 2. Install and connect it

Tell the person what is missing and ask before you run a command that installs something or changes
their configuration. They can also do each step in the app.

1. **Tether is not installed.** They download it from
   https://github.com/ldakhoa/tether/releases/latest, or you run this once they agree:

   ```sh
   brew install --cask ldakhoa/tether/tether
   ```

2. **The MCP server is off.** In Tether, they turn on **Enable MCP Server** in Settings ▸ Agents.
3. **Claude Code is not connected.** They click **Connect** next to Claude Code on the same page, or
   you run this once they agree:

   ```sh
   claude mcp add --scope user tether -- /Applications/Tether.app/Contents/MacOS/tether-mcp
   ```

4. A new Claude Code session then has the tools. Say so, and stop: do not look for another way to
   reach the device in this session.

On a computer that is not an Apple silicon Mac, say that Tether does not run there.

## 3. Read the guide of the installed version

The full guide comes with Tether and matches its version. Read it before the first device task:

```sh
/Applications/Tether.app/Contents/Helpers/tether skill show
```

If Tether was installed as command-line tools only, run `tether skill show`. When neither works, go on
with section 4, and trust the tools' own descriptions over this file.

## 4. The essentials

- **Pick the device.** `list_devices` shows what is there and what is booted. With several booted, pass
  the device's id or name as `device` on every call. Boot one with `boot_device` only if the task needs
  it, and leave a device the person was already using as it was.
- **Look before you act.** Call `describe_ui` with `refs=true` and `interactive_only=true`. Use
  `screenshot` for what the elements do not show, such as a custom view or a visual check.
- **Act on elements, not on coordinates.** Give `tap` a `ref` from the latest screen, a `label` or an
  `identifier`. `fill` completes the fields of a form, and `scroll` with `until` finds what is further
  down.
- **Check the result.** A tap that was sent did not necessarily work. Use `wait_for` or read the screen
  again before the next step. If the screen is not what you expected, find out why instead of
  repeating the tap.
- **Answer system prompts** with `get_alert` and `handle_alert`.
- **When the app misbehaves,** use `read_logs` and `list_crash_reports`.
- **Leave decisions to the person.** Some tools ask them first, in Tether. If they say no, do not look
  for a way around it. Never ask for a passcode or a password in the chat.

The person sees the same screen and may be using it. Tell them in the end what you did and what the
screen showed.
