# Security

Tether controls devices, runs an MCP server that agents connect to, and can record HTTPS traffic
through its own proxy, so problems in it can matter. Reports are welcome.

## Reporting a vulnerability

Report it privately: on the repository's **Security** tab choose **Report a vulnerability**
([direct link](https://github.com/ldakhoa/tether/security/advisories/new)). Please do not open a
public issue for it.

Say which version or commit you used, what an attacker needs (local access, a paired device, an
app on the device, a page in a web view) and the steps that show the problem. Leave out captures
or logs of a real device that show personal data.

You should hear back within a week. A fix goes into the next release, and the advisory is
published with credit to you unless you ask otherwise.

## What counts

- An agent or a script doing something that should have asked for approval, without asking.
- Anything reaching the MCP server, the capture proxy or remote control from outside the Mac, or
  from another user account on it, without being paired or allowed.
- Captured traffic, the proxy's certificate key, pairing keys or diagnostics exports ending up
  somewhere they should not, or an export that still holds names, paths or device identifiers.
- The update check accepting an update that is not signed with Tether's update key.

Only the latest release and `main` are supported.

## What Tether does on purpose

- The MCP server is off until you turn it on and listens on a Unix socket in your own account,
  not on the network.
- Captured traffic shows credentials as the app sent them. It stays on your Mac.
- An agent that you connected can read the screen of the devices in Tether. Approvals cover
  risky actions (see "You stay in charge" in the [README](README.md#built-for-coding-agents)),
  not reading.
