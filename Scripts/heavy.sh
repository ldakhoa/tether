#!/bin/bash
# Runs one heavy command at a time across every agent and terminal working in this checkout,
# at low priority, so the Mac stays usable while several of them build and test.
#
#   Scripts/heavy.sh swift build -j 8
#   Scripts/heavy.sh cargo test -j 8
#   Scripts/heavy.sh xcodebuild -jobs 8 ...
#   Scripts/heavy.sh --try make test-core    # optional check, exit 75 if the Mac is busy
#   Scripts/heavy.sh --quick cargo test -j 4 -p tether-cli name_of_a_test    # a short job
#
# Wrap builds and test runs. Do not wrap anything that keeps running (a server, the app, a log
# stream): it would hold the lock and stop everyone else. Simulators are booted through
# Scripts/with-simulator.sh, which calls this script for the boot.
#
# Before the command starts, the script waits while macOS reports memory pressure at or above
# TETHER_HEAVY_WAIT_LEVEL (2 is warning, 4 is critical; the default is 4), for at most
# TETHER_HEAVY_WAIT_SECONDS (default 600), then runs the command anyway.
#
# A command that has to wait says which command it waits for, from which checkout, for how long
# that has been running and how many others wait, so that whoever started it can do something
# else in the meantime.
#
# --quick is for a job of a few seconds, such as one filtered test of code that is already built.
# It does not wait behind the long builds: one quick job at a time may run beside the heavy
# command, with at most 4 parallel jobs (-j 4). It is stopped with exit status 124 after
# TETHER_HEAVY_QUICK_SECONDS (default 120); run it again without --quick then. While macOS reports
# any memory pressure, a quick job waits its turn like every other command.
#
# A command that is already inside the lock runs directly, so scripts may call this freely.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lib/cargo-target.sh
source "$here/lib/cargo-target.sh"

lock="${TETHER_HEAVY_LOCK:-/tmp/tether-heavy.lock}"
# Who holds the lock: process, start time, checkout and command, a line each. The arguments stay
# out of it, because they can hold anything.
holder="${TETHER_HEAVY_LOCK:-$HOME/Library/Caches/tether/heavy}.holder"

# Says on standard error what this command is about to wait for, if the lock is taken.
announce_wait() {
    local pid="" started="" checkout="" command="" others
    if /usr/bin/lockf -k -s -t 0 "$lock" true 2>/dev/null; then return; fi
    { read -r pid && read -r started && read -r checkout && read -r command; } 2>/dev/null <"$holder" || true
    others=$(($(pgrep -f "^/usr/bin/lockf -k $lock " | wc -l) - 1))
    # A checkout with an older copy of this script does not say that it holds the lock.
    if [[ -n $command && $pid =~ ^[0-9]+$ && $started =~ ^[0-9]+$ ]] && kill -0 "$pid" 2>/dev/null; then
        echo "heavy.sh: waiting for \`$command\` in $checkout, running for $((($(date +%s) - started) / 60)) min." >&2
    else
        echo "heavy.sh: waiting for another build or test run." >&2
    fi
    if [ "$others" -gt 0 ]; then echo "heavy.sh: $others more in line." >&2; fi
}

if [ "${1:-}" = "--inside-lock" ]; then
    shift
    # This process becomes the command, so its number stays right until the lock is free again.
    { mkdir -p "$(dirname "$holder")" && printf '%s\n' "$$" "$(date +%s)" "$(basename "$(dirname "$here")")" \
        "${1##*/}$([[ ${2:-} =~ ^[a-z][a-z-]*$ ]] && echo " $2")" >"$holder"; } 2>/dev/null || true
    level="${TETHER_HEAVY_WAIT_LEVEL:-4}"
    limit="${TETHER_HEAVY_WAIT_SECONDS:-600}"
    waited=0
    while [ "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)" -ge "$level" ] \
        && [ "$waited" -lt "$limit" ]; do
        if [ "$waited" -eq 0 ]; then
            echo "heavy.sh: the Mac is short of memory; waiting up to ${limit} s before starting." >&2
        fi
        sleep 5
        waited=$((waited + 5))
    done
    # Hosted Fleet tests run the hub, daemon and lease monitor under this
    # lock. Inherit runner priority so a busy guest does not get a ten-point
    # advantage over the processes responsible for enforcing its lease.
    if [[ ${TETHER_HEAVY_INHERIT_PRIORITY:-0} == 1 && ${GITHUB_ACTIONS:-} == true &&
          ${RUNNER_ENVIRONMENT:-} == github-hosted ]]; then
        echo "heavy.sh: inheriting GitHub runner priority inside the lock." >&2
        exec "$@"
    fi
    exec nice -n 10 "$@"
fi

# Runs a quick job for at most $1 seconds, then ends it with everything it started.
if [ "${1:-}" = "--inside-quick-lock" ]; then
    shift
    # shellcheck disable=SC2016
    exec nice -n 10 /usr/bin/perl -e '
        use POSIX ();
        my $limit = shift;
        my $child = fork() // die "heavy.sh: cannot start the command: $!\n";
        if (!$child) {
            setpgrp(0, 0);
            exec { $ARGV[0] } @ARGV or do { print STDERR "heavy.sh: $ARGV[0]: $!\n"; POSIX::_exit(127) };
        }
        setpgrp($child, $child);
        my $stop = sub {
            kill TERM => -$child;
            for (1 .. 50) { last unless kill 0 => -$child; waitpid($child, POSIX::WNOHANG()); select(undef, undef, undef, 0.1) }
            kill KILL => -$child;
        };
        for my $name (qw(INT TERM HUP)) { $SIG{$name} = sub { $stop->(); exit 130 } }
        $SIG{ALRM} = sub {
            print STDERR "heavy.sh: stopped after $limit s; run it again without --quick.\n";
            $stop->();
            exit 124;
        };
        alarm $limit;
        waitpid($child, 0);
        exit($? & 127 ? 128 + ($? & 127) : $? >> 8);
    ' "$@"
fi

options=(-k)
quick=0
if [[ ${1:-} == --try ]]; then
    shift
    options+=(-t 0)
elif [[ ${1:-} == --quick ]]; then
    shift
    quick=1
fi

if [ "$#" -eq 0 ]; then
    echo "usage: Scripts/heavy.sh [--try | --quick] command [arguments...]" >&2
    exit 64
fi

if [[ "${1##*/}" == cargo && "${2:-}" == clean && "${CARGO_TARGET_DIR%/}" == "$TETHER_SHARED_TARGET" ]]; then
    echo "Refusing to clean the shared Tether Cargo cache." >&2
    exit 64
fi

if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
    exec "$@"
fi

export TETHER_HEAVY_HELD=1
if [ "$quick" = 1 ]; then
    if [ "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)" -lt "${TETHER_HEAVY_QUICK_LEVEL:-2}" ]; then
        exec /usr/bin/lockf -k "$lock.quick" "$here/heavy.sh" \
            --inside-quick-lock "${TETHER_HEAVY_QUICK_SECONDS:-120}" "$@"
    fi
    echo "heavy.sh: the Mac is short of memory; this quick job waits its turn." >&2
fi
if [ "${#options[@]}" -eq 1 ]; then announce_wait; fi
exec /usr/bin/lockf "${options[@]}" "$lock" "$here/heavy.sh" --inside-lock "$@"
