"""CPU time and peak memory of the processes involved: the host and the app under test."""

import re
import subprocess
import threading
import time

from .stats import parse_cputime


def process_stats_macos(pid):
    """(cpu seconds, resident KiB) of a macOS process, or None when it is gone."""
    result = subprocess.run(["ps", "-o", "cputime=,rss=", "-p", str(pid)], capture_output=True, text=True)
    fields = result.stdout.split()
    if result.returncode or len(fields) != 2:
        return None
    return parse_cputime(fields[0]), int(fields[1])


def process_tree_macos(pid):
    """`pid` and its descendants."""
    result = subprocess.run(["ps", "-A", "-o", "pid=,ppid="], capture_output=True, text=True)
    children = {}
    for line in result.stdout.splitlines():
        child, parent = (int(x) for x in line.split())
        children.setdefault(parent, []).append(child)
    found, todo = [], [pid]
    while todo:
        current = todo.pop()
        found.append(current)
        todo.extend(children.get(current, []))
    return found


class Meter:
    """Samples a set of processes on a background thread: CPU seconds used and peak RSS in MiB.

    `read` returns {name: (cpu_seconds, rss_kib)} for the processes that exist now; processes
    that start later are picked up, and one that exits keeps the CPU it had used."""

    def __init__(self, read, interval=0.2):
        self.read = read
        self.interval = interval
        self.first, self.last, self.peak = {}, {}, {}
        self._stop = threading.Event()
        self._thread = None

    def _sample(self):
        try:
            current = self.read()
        except Exception:
            return
        for name, (cpu, rss) in current.items():
            self.first.setdefault(name, cpu)
            self.last[name] = cpu
            self.peak[name] = max(self.peak.get(name, 0), rss)

    def start(self):
        self._sample()
        self._thread = threading.Thread(target=self._loop, daemon=True)
        self._thread.start()

    def _loop(self):
        while not self._stop.wait(self.interval):
            self._sample()

    def stop(self):
        self._stop.set()
        if self._thread:
            self._thread.join(timeout=2)
        self._sample()
        return {
            name: {"cpu_s": self.last[name] - self.first[name], "peak_mb": self.peak[name] / 1024}
            for name in self.last
        }


def merge(results):
    """Add the CPU of several turns and keep the largest peak, per process name."""
    merged = {}
    for result in results:
        for name, value in result.items():
            entry = merged.setdefault(name, {"cpu_s": 0.0, "peak_mb": 0.0})
            entry["cpu_s"] += value["cpu_s"]
            entry["peak_mb"] = max(entry["peak_mb"], value["peak_mb"])
    return merged


def android_proc_stats(shell, pid):
    """(cpu seconds, resident KiB) of an Android process read from /proc; `shell` runs a command
    on the device and returns its output. Peak memory is the kernel's high-water mark."""
    stat = shell(f"cat /proc/{pid}/stat")
    status = shell(f"cat /proc/{pid}/status")
    if not stat.strip() or "VmHWM" not in status:
        return None
    after_name = stat.rsplit(")", 1)[1].split()
    ticks = int(after_name[11]) + int(after_name[12])  # utime + stime, in 1/100 s
    hwm = int(re.search(r"VmHWM:\s+(\d+)", status).group(1))
    return ticks / 100.0, hwm
