# Tether Cloud

Ask your agent to check a change on your own Mac. For example,

> Test this commit on an iPhone 17. Show me the simulator privately, verify the new confirmation text, and release it when you're done.

Start with [the setup guide](../../docs/fleet-cloud-ios.md). Use your agent’s existing connection to the Mac, an approved Fleet project, or a result from your trusted macOS build job. The connection and permission to build are separate from the skill.

## Give an agent the instructions

- This folder is a skill-only plugin in both Tether catalogs. Choose **Tether Cloud**. Loading it does not start a server, install Xcode or change your agent's permissions.
- For an Agent Skills client, run `tether-fleet instructions cloud --export-skill "$HOME/.agents/skills"` with the correct skills directory. This creates a new folder without overwriting an existing one. You can also copy [the entire skill folder](skills/tether-cloud). For a file upload, zip that folder with `tether-cloud/SKILL.md` inside. The optional script needs Python 3.9+, Git and `tether-fleet` on the agent’s PATH.
- For a client with instructions only, point it at [SKILL.md](skills/tether-cloud/SKILL.md) and its two references. The same text travels with `tether-fleet instructions cloud` and the MCP tool `get_testing_guide` with topic `cloud`.

A shell without private network access can [prepare a handoff](../../docs/fleet-cloud-ios.md#hand-off-a-check) for a trusted runner. An agent that can only read a repository can inspect a trusted CI result.
