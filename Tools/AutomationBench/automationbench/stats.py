"""Summary statistics for timing samples. Standard library only."""

import math
import statistics


def percentile(values, fraction):
    """Nearest-rank percentile (fraction 0 to 1), the definition `Tools/TapTiming` uses for p95."""
    if not values:
        return None
    ordered = sorted(values)
    rank = max(1, math.ceil(fraction * len(ordered)))
    return ordered[rank - 1]


def summarize(values):
    """p50, p95, mean, min, max and count of a list of milliseconds. Empty input gives None fields."""
    if not values:
        return {"n": 0, "p50": None, "p95": None, "mean": None, "min": None, "max": None}
    return {
        "n": len(values),
        "p50": statistics.median(values),
        "p95": percentile(values, 0.95),
        "mean": statistics.fmean(values),
        "min": min(values),
        "max": max(values),
    }


def parse_cputime(text):
    """`ps -o cputime` output ([[H:]M:]S.cc, or days-hours) as seconds."""
    text = text.strip()
    days = 0
    if "-" in text:
        day, text = text.split("-", 1)
        days = int(day)
    seconds = 0.0
    for part in text.split(":"):
        seconds = seconds * 60 + float(part)
    return days * 86400 + seconds
