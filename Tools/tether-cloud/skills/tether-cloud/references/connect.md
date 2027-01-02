# Connect an agent

Start by asking the environment what it can do. An agent terminal already running on the approved Mac can go straight to the connected Mac steps. If it only edits a remote checkout, keep compatible tests and supported SwiftUI previews there. A preview does not verify a native iOS build.

For setup, first show the owner the repository, exact branch or revision, scheme and product, allowed agent, proposed device pool, install permission and viewing audience. Explain which account runs the code. Confirm authorization before changing any settings or starting a service. Use `tether-fleet instructions cloud --export-skill DIR` to copy this complete skill into a new `DIR/tether-cloud` if requested.

## Private Fleet setup

Use a Fleet hub reachable over HTTPS from the agent and Mac. Each side makes outbound connections. A local-only hub on the Mac cannot be reached at the agent's localhost. Check network policy and the hub origin. Do not change tunnels, account access or firewall rules without approval.

1. The owner chooses one trusted repository, branch, shared scheme, project or workspace, and product. Check Xcode on the Mac. The build user needs Git read access, dependencies and disk space. Fresh checkouts reject submodules and unresolved Git LFS files. Build scripts run with the Mac user's privileges. Treat the account as a build machine.
2. In Fleet Settings → Tokens, the same account creates a **View the fleet and write builds** token for the Mac and a separate **View the fleet and control virtual devices** token for each agent. Give each environment only its own token through its secret store as `TETHER_HUB_API_TOKEN` or a private file named by `TETHER_HUB_API_TOKEN_FILE`. Set `TETHER_HUB_URL` on both. Never put credentials in prompts, Git, flags, logs or MCP arguments. The Mac writer can change the team library. Scope device access to a disposable pool.
3. On the Mac run `tether-fleet builder setup notes --json`. This reads the token and prints a public project address like `notes@BUILDER_ID` and generic MCP arguments. It grants nothing. Put the full address in `PROJECT` on the agent. The name before the @ is local to this writer.
4. With the agent's token run `tether-fleet builder check "$PROJECT" --json` or call `get_build_access` on the configured MCP server. Return only the public `agentId` to the owner. With no worker yet, `notSeen` is expected.
5. The owner reviews the **exact full commit** on the Mac. Set `REPO` to the trusted Git URL without credentials, or an absolute path to a Git checkout on the Mac. Set `BRANCH`, `SHA` and `AGENT_ID` there. Substitute the actual app details.

```sh
tether-fleet builder serve notes --allow-agent "$AGENT_ID" \
  --repo "$REPO" --branch "$BRANCH" --commit "$SHA" \
  --workspace Notes.xcworkspace --scheme Notes --product Notes.app
```

Use `--project Notes.xcodeproj` in place of the workspace when appropriate. Keep the terminal open. This serves one matching build and exits. It stops waiting after ten minutes. The fetched branch tip must equal the requested SHA. No agent can supply the repository, branch, build command or scheme in a request. Only if the owner explicitly trusts every future writer, `--trust-branch` replaces `--commit "$SHA"` and serves successive tips until stopped. Never enable that for unreviewed contributions. Optional `--share-errors` shares up to five compiler messages with the requester. Source text may appear. To pause, stop the builder. Revoke the agent’s token in Settings → Tokens to remove access.

## Agent interfaces

- For a shell, use `tether-fleet` directly. No MCP server is required.
- For stdio MCP, start `tether-fleet mcp --build-project "$PROJECT"` beside the agent. Set environment variables on that process. Add `--allow-devices --allow-installs` only for device work. Add `--watch-private` only for owner-approved viewing. To preview a client configuration, run `tether-fleet setup agent json --build-project "$PROJECT"`. Review any client-specific setup before writing files.
- For an HTTPS integration, use the agent's bearer token with JSON `POST /api/v1/builders`. Check access with `{"action":"check","project":"…","commit":"…"}`. Generate a new 32-character lowercase hexadecimal ID. Send `{"action":"request","id":"…","project":"…","commit":"…"}` once, then read `{"action":"status","id":"…","project":"…"}`. Use `cancel` for an abandoned pending job. Keep the token, ID and project fixed. A build response is under `job`. Device control also needs a Fleet client or an implementation of its device protocol.
- A CI integration must attest to the exact revision and simulator artifact. If all you have is a branch name, build label or an unverified upload, ask for the trusted job result. Report which checks actually ran. With text alone, provide the required handoff and stop.

If the Mac has no disposable simulator pool, a build can still finish. Have the owner review the proposed lending configuration separately. Use an existing approved pool or stop at the verified build. Never choose a personal device to make a test pass.
