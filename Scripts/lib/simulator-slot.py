"""Runs a command while holding a place among the simulator sessions of this Mac.

    python3 simulator-slot.py alone  command [arguments...]
    python3 simulator-slot.py shared <udid>[,<udid>...] command [arguments...]

Scripts/with-simulator.sh and Scripts/with-emulator.sh use it. A session that runs alone takes the
lock file exclusively, the way /usr/bin/lockf does, so it also keeps out (and waits for) a checkout
whose scripts still call lockf. Shared sessions hold the same file together, at most
TETHER_SIM_SLOTS of them (2 unless set), each with a lock on every device it names.

Whoever waits does so in a queue of its own (the ".turn" file), so a row of shared sessions cannot
keep a session that wants to run alone waiting forever.

The locks belong to this process, not to the command: a server the command leaves running does not
keep the place taken.
"""

import fcntl
import os
import signal
import subprocess
import sys
import time

LOCK = os.environ.get("TETHER_SIM_LOCK") or "/tmp/tether-simulator.lock"


def take(path, how):
    """Opens and locks a file. None when `how` has LOCK_NB and someone else holds it."""
    handle = os.open(path, os.O_RDONLY | os.O_CREAT, 0o666)
    try:
        fcntl.flock(handle, how)
    except BlockingIOError:
        os.close(handle)
        return None
    return handle


def take_slot(count):
    while True:
        for number in range(1, count + 1):
            handle = take(f"{LOCK}.slot{number}", fcntl.LOCK_EX | fcntl.LOCK_NB)
            if handle is not None:
                return handle
        time.sleep(0.5)


def main():
    arguments = sys.argv[1:]
    if len(arguments) < 2 or arguments[0] not in ("alone", "shared"):
        sys.exit(__doc__)
    mode, command = arguments[0], arguments[1:]
    devices = []
    if mode == "shared":
        devices, command = sorted(set(command[0].split(","))), command[1:]

    turn = take(f"{LOCK}.turn", fcntl.LOCK_EX)
    held = [take(LOCK, fcntl.LOCK_SH if mode == "shared" else fcntl.LOCK_EX)]
    if mode == "shared":
        held.append(take_slot(max(1, int(os.environ.get("TETHER_SIM_SLOTS") or 2))))
    os.close(turn)
    # In one order everywhere, so two sessions that name the same devices cannot block each other.
    held += [take(f"{LOCK}.{device}", fcntl.LOCK_EX) for device in devices]

    session = subprocess.Popen(command)
    # Ctrl-C and a closing terminal reach the command by themselves; it still has to clean up.
    signal.signal(signal.SIGINT, signal.SIG_IGN)
    signal.signal(signal.SIGHUP, signal.SIG_IGN)
    signal.signal(signal.SIGTERM, lambda received, _: session.send_signal(received))
    status = session.wait()
    sys.exit(status if status >= 0 else 128 - status)


main()
