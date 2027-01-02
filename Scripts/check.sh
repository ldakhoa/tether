#!/bin/bash
# The checks every change has to pass that need neither Xcode nor a device: nothing private in
# the tracked files, then the Rust workspace's formatting, lints and tests, then the development
# server middleware's tests. CI runs this on every pull request (.github/workflows/core.yml) and
# a cloud Claude session runs it before it may finish (.claude/hooks/on-stop.sh).
#
#   Scripts/check.sh
#
# Every check runs even when an earlier one fails. The script ends with the list of what failed
# and exits 1 if anything did. It installs nothing: it needs `cargo` (with rustfmt and clippy)
# and `node` 20.19 or later, and says so when one is missing.
#
# Left to a Mac, because they need Xcode: the Swift packages, the browser client (its tests load
# the WebAssembly build that Scripts/build-remote-core.sh makes) and the app. `make check` runs
# those as well.
set -uo pipefail

cd "$(dirname "$0")/.."
export PATH="/opt/homebrew/bin:$HOME/.cargo/bin:$PATH"
jobs="${JOBS:-8}"

# On a Mac, builds go through heavy.sh so that one runs at a time. Its lock is macOS's lockf.
heavy=()
[ -x /usr/bin/lockf ] && heavy=("$PWD/Scripts/heavy.sh")

failed=()

run() {
    local name="$1"; shift
    echo "==> $name"
    if "$@"; then
        echo "    passed"
    else
        failed+=("$name")
    fi
}

# What must never be published (CLAUDE.md, "What must never be committed"), as far as a script
# can tell: local notes, and the home folder or email address of whoever is running this.
nothing_private() {
    local ok=0 found
    found="$(git ls-files -- .reference | head -n 5)"
    if [ -n "$found" ]; then
        echo "error: .reference/ holds local notes and must not be tracked:" >&2
        echo "$found" >&2
        ok=1
    fi
    local needles=()
    case "$HOME" in /Users/?*|/home/?*) needles+=("$HOME") ;; esac
    local email; email="$(git config user.email || true)"
    [ -n "$email" ] && needles+=("$email")
    local needle
    for needle in ${needles[@]+"${needles[@]}"}; do
        found="$(git grep --untracked -nIF -e "$needle" -- . | cut -c1-160 | head -n 10)"
        if [ -n "$found" ]; then
            echo "error: these lines name this machine's home folder or your email address;" >&2
            echo "use a made-up one, such as /Users/someone or someone@example.com:" >&2
            echo "$found" >&2
            ok=1
        fi
    done
    return "$ok"
}

need() {
    command -v "$1" >/dev/null && return 0
    echo "error: $1 is not installed: $2" >&2
    return 1
}

rust() {
    need cargo "install Rust from https://rustup.rs" || return 1
    (cd Core && "$@")
}

# A pull request compiles every test and runs the ones its changes can reach. Anywhere else, and
# when that cannot be told, all of them run.
rust_tests() {
    if [ "${GITHUB_EVENT_NAME:-}" = pull_request ]; then
        local plan; plan="$(mktemp)"
        if python3 Scripts/ci/affected_tests.py plan > "$plan"; then
            export TETHER_TEST_PLAN="$plan"
            export CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUNNER="python3 $PWD/Scripts/ci/affected_tests.py run"
        fi
    fi
    rust ${heavy[@]+"${heavy[@]}"} cargo test --locked -j "$jobs" --workspace
}

middleware() {
    need node "install Node.js 20.19 or later" || return 1
    (cd Tools/tether-middleware && node --test)
}

run "Nothing private in the tracked files" nothing_private
run "Rust formatting (cargo fmt)" rust cargo fmt --all --check
run "Rust lints (cargo clippy)" rust ${heavy[@]+"${heavy[@]}"} \
    cargo clippy --locked -j "$jobs" --workspace --all-targets -- -D warnings
run "Rust tests (cargo test)" rust_tests
run "Development server middleware tests" middleware

echo
if [ "${#failed[@]}" -eq 0 ]; then
    echo "All checks passed."
    exit 0
fi
echo "Failed:"
printf '  %s\n' "${failed[@]}"
exit 1
