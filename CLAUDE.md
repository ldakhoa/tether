# Tether

Tether is a macOS app that mirrors and controls iPhones, iPads, iOS and watchOS simulators and
Android emulators, and exposes them to AI agents through an MCP server and a `tether` command-line
tool. The repository is public: `README.md` describes the product for people who use it, and this
file is for whoever changes it.

If `.reference/progress.md` exists (local notes, never committed), read it before starting: it holds
the current state, open work and the rules for this machine.

## Layout

[CONTRIBUTING.md](CONTRIBUTING.md#layout) says what each folder, package and crate holds. What the
tree does not show:

- Generated `.xcodeproj`/`.xcworkspace` files are not committed; `make generate` writes them.
- `tether-hub`, the fleet hub, builds for Linux too and must not depend on `tether-core`.
- The landing page has its own repository, `tether-site` (static HTML, CSS and JavaScript with no
  build step and no third-party requests).
- Every device pictured in `App/Screenshots/` and `App/DemoScreens/` shows Lakeside, the sample
  app in `Tools/LakesideDemo`, never a real device.

## Building and checking

Several agents and a person often share one Mac and one checkout, so heavy work is serialized. On
a Mac of your own the wrappers cost nothing.

- Wrap every build and test run in `Scripts/heavy.sh` (one at a time, low priority). Cap jobs at
  8 (`-j 8`, `-jobs 8`) and never use `swift test --parallel`. Do not wrap anything long-running
  (the app, a server, a log stream): it would hold the lock and stop everyone else.
- When several agents work on one change, assign one agent to run the full checks. Keep a single
  build or test request in the queue for that change. Share results for the same revision.
  For an optional local check, use `Scripts/heavy.sh --try <command>`. If the lock is busy it
  exits with status 75 without running the command. Continue other work instead of retrying in
  a loop. Required checks use the normal blocking command.
- Start anything that may wait or run for more than a minute as a background command and go on
  with other work: the session is told when it ends. Do not watch its output with `sleep` in a
  loop, which goes on sleeping after the command has finished. When `heavy.sh` has to wait, it
  prints which command it waits for and how many are in line.
- For a job of a few seconds on code that is already built, such as one filtered `swift test` or
  `cargo test --lib`, use `Scripts/heavy.sh --quick <command>` with `-j 4` (`node --test` takes
  `--test-concurrency=4`). It runs beside the heavy command instead of behind it, one quick job at
  a time, and is stopped after two minutes. What `make test-packages` built is in the checkout's
  `.build/packages`: pass that folder with `--scratch-path`, and the same `-Xswiftc
  -warnings-as-errors`, or Swift compiles the package again. Cargo and Swift still make it wait
  while another command uses the same build folder. Never use it for a full build, a whole test suite or a
  timing measurement; to measure time, use `Scripts/heavy.sh --alone <command>`, which keeps quick
  jobs out. Commands that are not safe beside a build, such as `cargo test` without `--lib`, wait
  their turn; `heavy.sh` lists the ones that are.
- Boot simulators only through `Scripts/with-simulator.sh <udid>[,<udid>...] <command>`. It accepts
  only devices named `TetherTest-...`; create your own and delete only the UDIDs you created. Take
  the simulator slot first, then `heavy.sh`. A session runs alone; with `--shared` first, two run
  side by side, each on its own device, which is right for checks and wrong for measuring time.
  `Scripts/with-emulator.sh` does the same for Android, always alone.
- On this Mac, `Scripts/heavy.sh` and the Rust binding scripts default `CARGO_TARGET_DIR` to
  `$HOME/Library/Caches/tether/cargo-target`. Worktrees share dependencies. Use the wrappers
  so Cargo can distinguish their workspace crates. To isolate a build, set `CARGO_TARGET_DIR`
  to an absolute directory for that command. GitHub Actions keeps its `Core/target` cache.
- Run the CLI and MCP helper from this worktree's `Core/build/` after `make core`. The next
  build can replace executables in the shared target. Keep Swift `.build` and Xcode `Derived`
  local to each worktree.
- Never run `cargo clean` on the shared cache or delete anything in it by hand. `make clean` keeps
  it intact. When less than 30 GB is free on the disk, `heavy.sh` trims it with
  `Scripts/trim-cargo-cache.py`. Dependencies and nearly all of what an existing checkout built
  stay. Incremental state, and crates built on their own that name no checkout, may go and are
  compiled again when needed.
  Once your branch is merged or dropped, remove the worktree you created
  (`git worktree remove <path>`, never `--force` over uncommitted work) and delete the temporary
  files and folders you wrote. Leave other sessions' worktrees and files alone.

`make` lists the commands that string the scripts together, each already wrapped in `heavy.sh`
with 8 jobs: `make setup` for a clean checkout, `make build`, `make run`, `make check` for the full
set of checks, and `make test-packages PACKAGE=TetherCore` (with `FILTER=<test>`) for one package.

What `make check` runs, from the repository root:

```sh
TETHER_RUST_FAST=1 Scripts/heavy.sh Scripts/build-core.sh         # make core: Rust core and its Swift bindings
TETHER_RUST_FAST=1 Scripts/heavy.sh Scripts/build-remote-core.sh  # make remote-core: remote protocol and bindings
# make test-core, then make lint (Clippy and the formatting check):
(cd Core && ../Scripts/heavy.sh cargo test -j 8 --workspace)
(cd Core && ../Scripts/heavy.sh cargo clippy -j 8 --workspace --all-targets -- -D warnings)
(cd Core && cargo fmt --all --check)
# make test-packages, each package in Packages/ with the same build folder:
(cd Packages/TetherCore && ../../Scripts/heavy.sh swift test --scratch-path ../../.build/packages \
  -j 8 -Xswiftc -warnings-as-errors)
Scripts/heavy.sh tuist generate --no-open       # make generate
# make test-app:
Scripts/heavy.sh xcodebuild -jobs 8 -workspace Tether.xcworkspace -scheme Tether \
  -destination platform=macOS -derivedDataPath Derived SWIFT_TREAT_WARNINGS_AS_ERRORS=YES test
```

`Scripts/check.sh` is the part of those checks that needs neither Xcode nor a device: nothing
private in the tracked files, the Rust workspace and the development server middleware. CI runs it
on every pull request, and a cloud Claude session cannot finish until it passes.

Build the bindings (`build-core.sh`, `build-remote-core.sh`) before `tuist generate` in a clean
checkout. Check test counts against what you expect: a pass with fewer tests than before usually
means something was not rebuilt.

## Commands in the shell

Commands usually run in zsh, in the folder where the last `cd` left it. These mistakes cost the most
time, because the command prints one line, does nothing and often still counts as a success:

- Quote every pattern that a program should expand: `grep -r --include='*.rs' word Core`,
  `find Core -name '*.rs'`. Unquoted, zsh stops with "no matches found" and runs nothing.
  A file pattern that matches nothing (`ls tests/*.rs`) stops the line in the same way, so list with
  `find` or `git ls-files` when you are not sure.
- Write `"${rev}:Packages/TetherCore/Package.swift"` with braces for a file at a commit. zsh reads
  `$rev:P` as a modifier of the variable.
- Give paths from the repository root, and change folder only in a subshell: `(cd Core && cargo fmt)`.
  A second `cd Core/crates` fails when the shell is already there.
- Find a file before you open it (`git ls-files '*Identity*'`), rather than guess its path from a
  type's name.
- Do not pipe a build or a test run into `tail` or `grep`: the pipe hides that it failed. Write to a
  file, print `$?`, then read the file.
- Guard a removal that uses a variable: `rm -f "${dir:?}"/*.log`.
- Expect Python to have only its standard library (no Pillow, NumPy or PyYAML), and no
  ImageMagick. `sips` crops, scales and converts images. To read a pixel, convert with
  `sips -s format bmp` and read the bytes with `struct`.

## Builds and identities

- Debug builds are `dev.tether.Tether.debug`, shown as "Tether Debug", with their own preferences,
  Application Support and Caches folders, socket and Keychain items. Release builds are
  `dev.tether.Tether`. All names come from `TetherIdentity` (Swift) and `AppIdentity` (Rust,
  `tether-core/src/identity.rs`); never hard-code them.
- The project signs ad hoc, so macOS takes each rebuilt app for a new one and asks again for
  camera access (the live mirror of a device on USB). With `TETHER_DEVELOPMENT_TEAM` set, `make`
  signs the app with that team's Apple Development certificate and the permissions stay.
- The app's test host is the Debug app in demo mode. Snapshot tests write PNGs to the folder in
  `TEST_RUNNER_TETHER_SNAPSHOT_DIR` when it is set.
- Do not run a Release build live on a machine where someone uses Tether: it shares their real
  preferences and socket.

## Testing on a shared Mac

- Never post synthetic mouse or keyboard events, move the pointer, or bring windows to the front.
  Reach UI states through launch arguments, demo mode, debug hooks, snapshot tests or Accessibility
  actions.
- Never write the Mac clipboard or a simulator's pasteboard (the simulator syncs it to the Mac).
- Never touch simulators, emulators or devices you did not create.

## What Claude Code refuses

An instruction can be forgotten in a long session, so `.claude/settings.json` turns the rules
that must never be broken into refusals:

- Commands that throw away uncommitted work (`git reset --hard`, `git checkout -- <path>`,
  `git restore`, `git clean`, `git stash drop`): the checkout is shared, and another session's
  uncommitted work cannot be brought back. To unstage a path, use `git reset -- <path>`.
- Staging everything (`git add -A`, `git add .`, `git add -u`, `git commit -a`), which would
  commit another session's work. Name the paths.
- `pbcopy` and `xcrun simctl pbcopy`, which write the clipboard of the person at the Mac.
- `xcrun simctl boot`, and `erase`, `delete` or `shutdown` with `all`: simulators are booted
  through `Scripts/with-simulator.sh`, and other people's are left alone.
- A build or test that is not wrapped in `Scripts/heavy.sh` (`.claude/hooks/require-heavy.pl`).
- Edits to `.claude/settings.json`, `.claude/hooks/` and `Scripts/check.sh`, because they decide
  what passes. The owner changes those.

The refusals match the text of a command, so they catch a slip and not every way of doing the
same thing. The rule still holds for a command they miss.

## Writing code

- Tether has its own design, described in [docs/DESIGN.md](docs/DESIGN.md): read it before changing
  anything a person sees. Build with system controls, materials, text styles and SF Symbols; draw a
  control only where the system has none that does the job.
- The iOS app is native Apple UI throughout.
- Write comments, names and documents for an outside reader.
- Tether is licensed under GPL-3.0 (`LICENSE`). Code adapted from elsewhere, and every new
  dependency, must have a license that allows that (MIT, BSD, Apache-2.0 and MPL-2.0 do), and
  adapted code gets a `NOTICE` entry (see `Packages/TetherSimulator/NOTICE`).

## What must never be committed

Everything tracked is published, and so is its history.

- No secrets. The signing identity, the notary profile and the private half of the update key
  stay in the Keychain; teams and bundle prefixes come from the environment
  (`TETHER_SIGN_IDENTITY`, `TETHER_NOTARY_PROFILE`, `TETHER_DEVELOPMENT_TEAM`,
  `TETHER_IOS_BUNDLE_PREFIX`). The only key in the repository is the public half of the update
  key, `TETHER_UPDATE_PUBLIC_KEY` in `Project.swift`.
- No absolute paths, personal names, email addresses, team IDs, host names or device identifiers.
  Tests and fixtures use made-up ones: `00000000-0000-0000-0000-00000000A001`, "Test iPhone",
  `/Users/someone`, `example.com`, `192.0.2.4`. Sanitize `devicectl` output before it becomes a
  fixture.
- No screenshots of real devices or real traffic: published images come from demo mode, or from
  a simulator and a sample app made for the recording.
- No progress notes, checklists, handover notes, results of one machine's test runs or research
  on other products. They go in `.reference/`, which is ignored. A document in the repository
  says how the product works, for a reader who was not there.
- Do not name competing products in tracked files or commit messages, and do not copy their
  names, artwork or wording. Apple's tools (Xcode, Device Hub, `devicectl`) may be named.

## Documentation

- `README.md` is the public description, and it is kept short: a visitor should see what Tether
  is on the first screen and be able to try it within minutes. A feature gets a line in its
  feature list, or a few words in a line that is already there. How the feature works goes in the
  guide for its area under `docs/`, or in the README of the package or tool it belongs to, in the
  same commit.
- When a feature changes what a kind of device can do, update the full table in
  `docs/devices.md`, and the short "What works where" table in `README.md` when the short answer
  changes. Retake the screenshots the README shows when the window changes
  (`App/Scripts/screenshots.sh`).
- `README.zh-CN.md` and `README.ja.md` translate the README's introduction, Install and feature
  list. Change them with the English text.
- The landing page, in the `tether-site` repository, repeats the headline features. Keep its
  claims no wider than the README's, and update it when the README's feature list changes.
- `Core/crates/tether-cli/skill/tether/` is what agents read: `SKILL.md` and `reference.md` change
  with the tools.

## Commits

- Small commits straight to `main`. The subject is a prose sentence about what the product now
  does ("Show the inspector's filters as a pop-up button when segments don't fit"), with a body in
  the same style wrapped at 100 columns.
- Each commit must build and pass its checks on its own.
- Stage only the paths you changed: another session may have uncommitted work in the same checkout.
- `.reference/` holds local research material and notes. It is ignored and must never be committed.
