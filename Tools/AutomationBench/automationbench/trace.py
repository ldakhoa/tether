"""Reader for the stage trace a host writes when `TETHER_TRACE_FILE` is set.

Each line is one JSON object `{"stage": "...", "start_ns": n, "end_ns": n, "detail": {...}}` on the
host's monotonic clock. The stages the host is expected to name are in `STAGES`; unknown names are
kept and listed after them.
"""

import json

from .stats import summarize

STAGES = [
    "mcp_transport",
    "target_resolution",
    "accessibility_traversal",
    "hit_testing",
    "input_dispatch",
    "waiting",
    "ui_discovery",
    "serialization",
]


def parse_spans(text):
    """Spans from JSON lines. Lines that are not objects with a stage and an ordered, integer time
    range are returned in `bad` rather than dropped silently."""
    spans, bad = [], []
    for number, line in enumerate(text.splitlines(), 1):
        if not line.strip():
            continue
        try:
            span = json.loads(line)
            stage, start, end = span["stage"], span["start_ns"], span["end_ns"]
            if not isinstance(stage, str) or isinstance(start, bool) or isinstance(end, bool):
                raise ValueError("types")
            if not isinstance(start, int) or not isinstance(end, int) or end < start:
                raise ValueError("range")
        except (ValueError, KeyError, TypeError):
            bad.append(number)
            continue
        spans.append(span)
    return spans, bad


def read_trace(path, offset=0):
    """Spans appended to `path` from byte `offset`, with the new end offset and bad line numbers."""
    try:
        with open(path, "rb") as stream:
            stream.seek(offset)
            data = stream.read()
    except FileNotFoundError:
        return [], offset, []
    # Leave a half-written last line for the next read.
    complete = data[: data.rfind(b"\n") + 1]
    spans, bad = parse_spans(complete.decode("utf-8", "replace"))
    return spans, offset + len(complete), bad


def summarize_spans(spans):
    """Per stage: count, total, p50, p95, mean and max of the durations in milliseconds."""
    by_stage = {}
    for span in spans:
        by_stage.setdefault(span["stage"], []).append((span["end_ns"] - span["start_ns"]) / 1e6)
    order = [s for s in STAGES if s in by_stage] + sorted(s for s in by_stage if s not in STAGES)
    result = {}
    for stage in order:
        durations = by_stage[stage]
        entry = summarize(durations)
        entry["total_ms"] = sum(durations)
        result[stage] = entry
    return result
