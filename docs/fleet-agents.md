# Connect agents and CI to a fleet

A short path from a working [fleet](team-simulators.md) to an agent or a CI job that uses its
devices. [Flow runs](fleet-runs.md#flow-runs) and [Flows](flows.md) have the details and the security
limits behind each step.

## 1. Let agents use a Mac

Fleet agents are off until the person running the Mac turns them on. In the app, enable
**Settings ▸ Remote ▸ Allow Fleet Agents**. For a standalone host, choose the line that fits:

| The Mac is for | Add to `tether serve --hub …` or `tether hub serve --join` |
| --- | --- |
| People and agents together, with someone at the Mac to approve | `--fleet-agent-access` |
| People and agents, nobody at the Mac | `--fleet-agent-access --detached --allow install_app` |
| Automation only | `--fleet-agent-access --fleet-agents-only --detached --allow install_app` |

Without `--allow install_app`, a CI run with a build stops with "Build installation needs
approval on the Mac, and nobody there could give it", followed by the option to add. Someone at
the Mac can also approve the install in Tether and choose **Always**.

An app installed in an iOS simulator runs as the Mac's user, with that user's files. Before a Mac
installs without asking, read
[What an installed build can reach](fleet-security.md#what-an-installed-build-can-reach).

On all three, a device keeps its apps, accounts and data after a session. For CI that must start
clean every time, use [disposable workers](fleet-disposable-workers.md#disposable-workers).

## 2. Create a token

Choose a token in the hub's **Settings ▸ Tokens**. Give each agent and each CI job its own, so you
can revoke one without stopping the others.

| To | Access | Who can create it |
| --- | --- | --- |
| Read builds and run reports | Read only | Everyone |
| Control devices and run flows | Device control | Administrators, developers and QA |
| Upload builds and record runs | Build write | Administrators, developers and QA |

CI needs two: one to control devices and one to write. Neither can do the other's work.

## 3. Connect an agent

The MCP server runs beside the agent and talks to the hub over HTTPS. It works on any computer:
no Mac, simulator or Tether app needed. `tether-fleet mcp` and `tether mcp fleet` are the same
server. Use [`tether-fleet`](fleet-cli.md) on Linux or where nothing else of Tether is installed.

Start with reports only, with a read-only token:

```json
{
  "mcpServers": {
    "tether-fleet": {
      "command": "tether-fleet",
      "args": ["mcp", "--hub", "https://fleet.example.com"],
      "env": { "TETHER_HUB_API_TOKEN": "${TETHER_HUB_API_TOKEN}" }
    }
  }
}
```

For Claude Code, save it as `.mcp.json` in the project. It fills in `${TETHER_HUB_API_TOKEN}` from
the environment it was started in, so the file holds no secret. For another client, check how it
passes secrets before you put the token in a file, and never commit one.

For Codex, in `~/.codex/config.toml`:

```toml
[mcp_servers.tether-fleet]
command = "tether-fleet"
args = ["mcp", "--hub", "https://fleet.example.com"]
env_vars = ["TETHER_HUB_API_TOKEN"]
```

To let the agent control devices, use a device control token and add switches to `args`:

| Switch | The agent can |
| --- | --- |
| `--allow-devices` | Read the screen's elements, tap, type and run flows on a device it holds |
| `--allow-screenshots` | See the screen as an image, which goes to its model provider |
| `--allow-installs` | Ask to install a build from the library |
| `--share-live` | Give teammates a link to watch |

Try it with "List the devices of the fleet, connect to a free one, open Settings and tell me the
OS version." The device is free again when the agent disconnects or its client quits.

## 4. Run flows from CI

On GitHub, use the [fleet-flow action](flows.md#reusable-github-action). Anywhere else, build the
app, then:

```sh
export TETHER_HUB_URL=https://fleet.example.com
# From the job's secrets: TETHER_HUB_API_TOKEN (device control) and TETHER_HUB_RUN_TOKEN (build write).
build=$(TETHER_HUB_API_TOKEN="$TETHER_HUB_RUN_TOKEN" tether-fleet builds upload MyApp.app.zip --json | jq -er .id)
tether-fleet flow run tests/mobile --build "$build" --parallel 2 --queue-seconds 120
```

| Exit code | Means |
| --- | --- |
| 0 | Every flow passed |
| 1 | The app failed a check |
| 2 | The run could not be done: no free device, a refused token, a refused install, no connection |

Treat 2 as a problem with the fleet, not the app.

## When it doesn't work

| What you see | What to check |
| --- | --- |
| "the hub did not accept the token (HTTP 401)" | The token was revoked or has expired, or it is a Mac's token. Create a new one in **Settings ▸ Tokens**. |
| "the token is not allowed to do this (HTTP 403)" | A read-only or build-write token was used to control devices, or a device control token to upload builds or record runs. A device request with a device control token that was revoked or has expired gets this answer too: create a new one. |
| No devices listed | The Mac doesn't allow fleet agents, or a [device pool](fleet-device-control.md#restrict-device-control-by-pool) leaves this token out. |
| "Build installation needs approval on the Mac" | Start the Mac's host with `--allow install_app`, or approve the install at the Mac and choose **Always**. |
| "The Mac declined the build installation" | Someone at the Mac declined it, or the device hold ended. |
| "Build installation failed on the Mac" | The build has to match the device's platform, architecture and minimum OS. An approval that nobody at the Mac answered in time ends this way too. |
| "signed by a certificate authority … does not trust" | The hub uses a private certificate authority, or does not send its intermediate certificates. Trust the root certificate on this machine, or serve the full chain: see [Operating a fleet](fleet-operations.md#a-private-certificate-authority). |
| "has expired" or "is not issued for" | Renew the hub's certificate, or use the host name it names. |
| "the token is not allowed to do this (HTTP 403)" in the MCP server's log, at its start | `--allow-devices` was given with a read-only or build-write token. The hub is asked once when the server starts; use a Device control token. |
| "Cannot reach" | Check the address, the port and the network, then run `tether-fleet doctor hub --hub https://fleet.example.com`. |
| "this run is not recorded on the hub because TETHER_HUB_RUN_TOKEN is not set" | The run went ahead without a run token, so `runs list` will not show it. Set `TETHER_HUB_RUN_TOKEN` to a Build write token to record it, or pass `--no-record` if you do not want that. |
| "The hub did not record this run" | `TETHER_HUB_RUN_TOKEN` was refused or may not record runs, or the hub could not be reached. The sentence says which; the result of the flows still counts. |
