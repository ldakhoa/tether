"""What a server under test needs beside its binaries, checked before a run."""

import os
from pathlib import Path

ANDROID_AGENT = "TetherAndroidAgent.dex"
FAST = "agent"


def android_reader(daemon_path, env):
    """Which reader a Tether host will use for Android emulator screens: "agent" (the on-device
    reader, tens of milliseconds a read) or a reason it will fall back to `uiautomator dump`
    (about two seconds a read). The host finds the dex through TETHER_ANDROID_AGENT_DEX or beside
    its executable. Without a host path the runner cannot tell."""
    merged = {**os.environ, **(env or {})}
    if merged.get("TETHER_ANDROID_UI_READER") == "0":
        return "uiautomator (TETHER_ANDROID_UI_READER=0)"
    override = merged.get("TETHER_ANDROID_AGENT_DEX")
    if override:
        return FAST if Path(override).is_file() else f"uiautomator (no file at TETHER_ANDROID_AGENT_DEX={override})"
    if not daemon_path:
        return "unknown (the host was started elsewhere)"
    folder = Path(daemon_path).resolve().parent
    if (folder / ANDROID_AGENT).is_file():
        return FAST
    return f"uiautomator (no {ANDROID_AGENT} beside {Path(daemon_path).name})"


def is_slow(reader):
    return reader.startswith("uiautomator")
