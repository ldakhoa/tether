# Agent eval

Coding agents that work on Tether make the same few mistakes again and again: a search that never ran because the
shell rejected its pattern, a path guessed instead of looked up, a failed test hidden behind a pipe. This eval gives
Claude Code tasks that provoke those mistakes and counts how often they still happen, so that a change to `CLAUDE.md`,
a skill, a setting, a hook, the system prompt or a script can be judged by a number.

```sh
Tools/AgentEval/run.py                                # every case, with the instructions at HEAD
Tools/AgentEval/run.py --working-tree                 # with your uncommitted edits to them
Tools/AgentEval/run.py --revision <commit>            # with the instructions at another commit
Tools/AgentEval/run.py --setup shell                  # with setups/shell laid over the checkout
Tools/AgentEval/run.py --case 'search-*' --trials 5
Tools/AgentEval/run.py --working-tree --prompts held-out
```

Runs use the `claude` command and whatever account it is signed in to, and count against that account's limits.

## A run

Each run is one headless Claude Code session in a throwaway clone, removed afterwards. Only the project's own
settings and instructions are loaded, not those in your home folder, and permission checks stay on (auto mode).
Builds and tests go to stand-ins in `toolchain/`, which read the test names from the sources and print what the real
tools would, so a run needs no compiler and takes no build lock. macOS refuses to start the real compilers from a
run, because they would build outside that lock. Cases that need devices talk to
`tether serve --demo` on a socket of their own; build it first with `make standalone-cli`.

A run passes when the task was done (`check`) and nothing slipped on the way. Do not compare single runs: use three
trials or more. Transcripts and a `summary.json` go to `.reference/agent-eval/`, which is ignored; they can hold
private paths, so they stay there.

## Change the instructions

A setup is a folder in `setups/`. Everything in it is optional:

- `append/<path>` is added to the end of that file in the clone.
- `files/<path>` replaces or adds a file: a skill, a hook, a script, `.claude/settings.json`.
- `settings.json` is passed to Claude Code on top of the project's settings.
- `system.md` is added to the system prompt.

`baseline` lays nothing over the checkout. `shell` runs commands in bash and starts each one in the repository root,
through two of Claude Code's settings.

Tune against the default prompts and look at the held-out ones only to confirm, or the advice ends up fitting the
questions.

## Add a case

Write `cases/<name>.toml` from something that really happened:

- `seen`: how often it happens in real work.
- `slips`: patterns in a tool's output that show the mistake. Errors of the shell itself count in every case.
- `prompts`: two wordings, the first for tuning and the second held out. Ask for work that leads to the mistake, and
  never mention it. Short tasks rarely provoke anything.
- `check`: a shell script that exits 0 when the task was done. `$ANSWER` is the final answer's file, `$SCRATCH` the
  folder the task may use and `$PROMPT` the number of the prompt.
- `setup`, `failing`, `host`, `mcp`, `bad_calls`, `hidden_exit`: a script to run first, tests that must fail, a demo
  device server, Tether's tools, patterns that a command must not match, and output that shows a failure which a pipe
  reported as a success.

Some cases pass from the start. They guard against advice that fixes one mistake and brings back another.
