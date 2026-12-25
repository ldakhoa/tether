#!/bin/bash
# Runs one heavy command at a time across every agent and terminal working in this checkout,
# at low priority, so the Mac stays usable while several of them build and test.
#
#   Scripts/heavy.sh swift build -j 8
#   Scripts/heavy.sh cargo test -j 8
#   Scripts/heavy.sh xcodebuild -jobs 8 ...
#   Scripts/heavy.sh --try make test-core    # optional check, exit 75 if the Mac is busy
#   Scripts/heavy.sh --quick cargo test -j 4 -p tether-cli --lib name_of_a_test    # a short job
#   Scripts/heavy.sh --alone Scripts/bench-web.sh ...    # nothing else beside it
#
# Wrap builds and test runs. Do not wrap anything that keeps running (a server, the app, a log
# stream): it would hold the lock and stop everyone else. Simulators are booted through
# Scripts/with-simulator.sh, which calls this script for the boot.
#
# Before the command starts, the script waits while macOS reports memory pressure at or above
# TETHER_HEAVY_WAIT_LEVEL (2 is warning, 4 is critical; the default is 4), for at most
# TETHER_HEAVY_WAIT_SECONDS (default 600), then runs the command anyway.
#
# When less than TETHER_HEAVY_FREE_GB (default 30, 0 for never) is free on the disk, the script
# first makes room in the Cargo cache that the checkouts share (Scripts/trim-cargo-cache.py).
#
# A command that has to wait says which command it waits for, from which checkout, for how long
# that has been running and how many others wait, so that whoever started it can do something
# else in the meantime.
#
# --quick is for a job of a few seconds, such as one filtered test of code that is already built.
# It does not wait behind the long builds: one quick job at a time may run beside the heavy
# command, with at most 4 parallel jobs (cargo gets 4 by default, swift needs
# -j 4 and node --test-concurrency=4). It is stopped
# with exit status 124 after TETHER_HEAVY_QUICK_SECONDS (default 120); run it again without --quick
# then. It has no terminal to read from. When macOS reports any memory pressure at the start, a
# quick job waits its turn like every other command.
#
# Only these run as quick jobs: cargo check, cargo clippy, cargo test --lib, swift build, swift test
# and node --test. Everything else waits its turn. Checkouts share one Cargo target folder, and a
# test that starts a built program (cargo test without --lib) could find another checkout's there.
# While the same checkout builds its Rust bindings, a quick swift job can miss them and fail.
#
# --alone keeps quick jobs out too, for measuring time. It has to be on the outermost heavy.sh.
#
# A command that is already inside the lock runs directly, so scripts may call this freely.
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
# shellcheck source=lib/cargo-target.sh
source "$here/lib/cargo-target.sh"

lock="${TETHER_HEAVY_LOCK:-/tmp/tether-heavy.lock}"
# Who holds the lock: process, start time, checkout and command, a line each. Of the
# arguments only the subcommand of cargo, swift and make is kept, because the rest can hold anything.
holder="${TETHER_HEAVY_LOCK:-$HOME/Library/Caches/tether/heavy}.holder"

# Says on standard error what this command is about to wait for, if the lock is taken.
announce_wait() {
    local pid="" started="" checkout="" command="" others
    if /usr/bin/lockf -k -s -t 0 "$lock" true 2>/dev/null; then return; fi
    { read -r pid && read -r started && read -r checkout && read -r command; } 2>/dev/null <"$holder" || true
    # The holder is one of them. It may be gone by now, and then there may be none.
    others=$(($({ pgrep -f "^/usr/bin/lockf -k (-t 0 )?$lock " || true; } | wc -l) - 1))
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
        "${1##*/}$([[ ${1##*/} =~ ^(cargo|swift|make)$ && ${2:-} =~ ^[a-z][a-z-]*$ ]] && echo " $2")" >"$holder"; } 2>/dev/null || true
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
    if [ "$(df -g "$HOME" | awk 'END { print $4 }')" -lt "${TETHER_HEAVY_FREE_GB:-30}" ]; then
        # A quick job uses the cache too: let it finish, and keep the next one out meanwhile.
        /usr/bin/lockf -k -t 300 "$lock.quick" \
            nice -n 10 "$here/trim-cargo-cache.py" --automatic >&2 || true
    fi
    if [ "${TETHER_HEAVY_ALONE:-}" = 1 ]; then
        unset TETHER_HEAVY_ALONE
        set -- /usr/bin/lockf -k "$lock.quick" "$@"
    fi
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

# Runs a quick job for at most $1 seconds, then ends it with its process group and descendants. A
# process that has cut itself loose from both, as a daemon does, goes on, as after any command.
if [ "${1:-}" = "--inside-quick-lock" ]; then
    shift
    # shellcheck disable=SC2016
    exec nice -n 10 /usr/bin/perl -e '
        use POSIX ();
        my $limit = shift;
        # The command starts only once its guard (below) runs, and never if this process ends first.
        pipe(my $gate, my $opener) or die "heavy.sh: $!\n";
        my $child = fork() // die "heavy.sh: cannot start the command: $!\n";
        if (!$child) {
            setpgrp(0, 0);
            close $opener;
            sysread($gate, my $word, 1) or POSIX::_exit(1);
            close $gate;
            # In a process group of its own, a job that reads the terminal would hang.
            open STDIN, "<", "/dev/null" if -t STDIN;
            exec { $ARGV[0] } @ARGV or do { print STDERR "heavy.sh: $ARGV[0]: $!\n"; POSIX::_exit(127) };
        }
        setpgrp($child, $child);
        my $stop = sub {
            my (%children, @all);
            for (`/bin/ps -axo pid=,ppid=`) { push @{ $children{$2} }, $1 if /(\d+)\s+(\d+)/ }
            my @next = ($child);
            while (defined(my $pid = shift @next)) { push @all, $pid; push @next, @{ $children{$pid} || [] } }
            kill TERM => -$child, @all;
            for (1 .. 50) { waitpid($child, POSIX::WNOHANG()); last unless kill 0 => -$child, @all; select(undef, undef, undef, 0.1) }
            kill KILL => -$child, @all;
        };
        # Killed at once (SIGKILL), this process can stop nothing. The guard then sees its end of the
        # pipe close without a word, and stops the job.
        pipe(my $ear, my $mouth) or die "heavy.sh: $!\n";
        my $guard = fork() // die "heavy.sh: $!\n";
        if (!$guard) {
            setpgrp(0, 0);
            close $_ for $mouth, $gate, $opener;
            open $_, "+<", "/dev/null" for *STDIN, *STDOUT, *STDERR;
            $stop->() unless sysread($ear, my $word, 1);
            POSIX::_exit(0);
        }
        close $_ for $ear, $gate;
        $SIG{PIPE} = "IGNORE";
        my $leave = sub { syswrite($mouth, "."); waitpid($guard, 0); exit $_[0] };
        for my $name (qw(INT TERM HUP)) { $SIG{$name} = sub { $stop->(); $leave->(130) } }
        $SIG{ALRM} = sub {
            print STDERR "heavy.sh: stopped after $limit s; run it again without --quick.\n";
            $stop->();
            $leave->(124);
        };
        alarm $limit;
        syswrite($opener, ".");
        close $opener;
        waitpid($child, 0);
        my $status = $?;
        alarm 0;
        $leave->($status & 127 ? 128 + ($status & 127) : $status >> 8);
    ' "$@"
fi

# Whether a command may run beside the heavy one (see --quick at the top).
may_be_quick() {
    local tool="${1##*/}" job="${2:-}" argument lib=0
    case "$tool $job" in
        "cargo check" | "cargo clippy" | "swift build" | "swift test" | "node --test") return 0 ;;
        "cargo test") ;;
        *) return 1 ;;
    esac
    for argument in "${@:3}"; do
        case "$argument" in
            --) break ;;
            --lib) lib=1 ;;
            --test | --test=* | --tests | --bin | --bin=* | --bins | --bench | --bench=* | --benches | \
                --example | --example=* | --examples | --all-targets) return 1 ;;
        esac
    done
    [ "$lib" = 1 ]
}

# Ends the script when a quick job asks for more than 4 parallel jobs, or leaves the number to swift
# or node, which take one for each core.
check_quick_jobs() {
    local tool="${1##*/}" argument value given=0 next=0 fine=1
    for argument in "${@:2}"; do
        if [ "$next" = 1 ]; then
            value="$argument"
        elif [[ $argument == -- ]]; then
            break
        elif [[ $argument == --parallel && $tool == swift ]]; then
            value=all
        elif [[ $argument =~ ^(--jobs|--test-concurrency|-[vq]*j)$ ]]; then
            next=1
            continue
        elif [[ $argument =~ ^(--jobs=|--test-concurrency=|-[vq]*j=?)(.+)$ ]]; then
            value="${BASH_REMATCH[2]}"
        else
            continue
        fi
        next=0
        given=1
        if [[ ! $value =~ ^[1-4]$ ]]; then fine=0; fi
    done
    if [[ $fine == 1 && ( $given == 1 || $tool == cargo ) ]]; then return; fi
    echo "heavy.sh: a quick job runs beside another build, with at most 4 parallel jobs: use" \
        "$([[ $tool == node ]] && echo --test-concurrency=4 || echo "-j 4")." >&2
    exit 64
}

options=(-k)
quick=0
if [[ ${1:-} == --try ]]; then
    shift
    options+=(-t 0)
elif [[ ${1:-} == --quick ]]; then
    shift
    quick=1
elif [[ ${1:-} == --alone ]]; then
    shift
    export TETHER_HEAVY_ALONE=1
fi

if [[ $# -eq 0 || $1 == --* ]]; then
    echo "usage: Scripts/heavy.sh [--try | --quick | --alone] command [arguments...]" >&2
    exit 64
fi

if [[ "${1##*/}" == cargo && "${2:-}" == clean && "${CARGO_TARGET_DIR%/}" == "$TETHER_SHARED_TARGET" ]]; then
    echo "Refusing to clean the shared Tether Cargo cache." >&2
    exit 64
fi

if [ "${TETHER_HEAVY_HELD:-}" = "1" ]; then
    # A quick job does not hold the build lock, and must not wait for it either.
    if [ "${TETHER_HEAVY_QUICK:-}" = 1 ]; then
        if ! may_be_quick "$@"; then
            echo "heavy.sh: a quick job cannot start this command. Run the whole job without --quick." >&2
            exit 64
        fi
        check_quick_jobs "$@"
    fi
    exec "$@"
fi

export TETHER_HEAVY_HELD=1 TETHER_SHARED_TARGET
unset TETHER_HEAVY_QUICK
if [ "$quick" = 1 ]; then
    seconds="${TETHER_HEAVY_QUICK_SECONDS:-120}"
    if [[ ! $seconds =~ ^[1-9][0-9]*$ ]]; then
        echo "heavy.sh: TETHER_HEAVY_QUICK_SECONDS must be a number of seconds, not '$seconds'." >&2
        exit 64
    fi
    if ! may_be_quick "$@"; then
        echo "heavy.sh: this command cannot be a quick job; it waits its turn (see the top of heavy.sh)." >&2
    elif [ "$(sysctl -n kern.memorystatus_vm_pressure_level 2>/dev/null || echo 1)" -ge "${TETHER_HEAVY_QUICK_LEVEL:-2}" ]; then
        echo "heavy.sh: the Mac is short of memory; this quick job waits its turn." >&2
    else
        check_quick_jobs "$@"
        if ! /usr/bin/lockf -k -s -t 0 "$lock.quick" true 2>/dev/null; then
            echo "heavy.sh: waiting for another quick job, or a command that runs alone." >&2
        fi
        export TETHER_HEAVY_QUICK=1 CARGO_BUILD_JOBS=4
        exec /usr/bin/lockf -k "$lock.quick" "$here/heavy.sh" --inside-quick-lock "$seconds" "$@"
    fi
fi
if [ "${#options[@]}" -eq 1 ]; then announce_wait; fi
exec /usr/bin/lockf "${options[@]}" "$lock" "$here/heavy.sh" --inside-lock "$@"
