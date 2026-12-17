"""The fixture's own event log, the ground truth for what an automation server really did.

Each line of `bench.events` is one JSON object (see `fixtures/ios/Shared/BenchLog.swift`):
`launch`, `tap` (a control's action fired), `state` (what the screen shows afterwards) and
`screen`. Unparseable or partly written lines are skipped, never guessed at.
"""

import json
import time


def parse(text):
    events = []
    for line in text.splitlines():
        line = line.strip()
        if not line:
            continue
        try:
            event = json.loads(line)
        except ValueError:
            continue
        if isinstance(event, dict):
            events.append(event)
    return events


class EventLog:
    """Reads a fixture's log through a `read` function that returns the whole file's text."""

    def __init__(self, read):
        self._read = read

    def events(self):
        return parse(self._read())

    def mark(self):
        return len(self.events())

    def since(self, mark):
        return self.events()[mark:]

    def count(self, control, events=None):
        """How many times `control` has fired a tap since the app launched."""
        events = self.events() if events is None else events
        return sum(1 for e in events if e.get("event") == "tap" and e.get("control") == control)

    def current_screen(self, events=None):
        events = self.events() if events is None else events
        screen = "home"
        for event in events:
            if event.get("event") == "launch":
                screen = "home"
            elif event.get("event") == "screen":
                screen = event.get("name", screen)
        return screen

    def last_order(self, events=None):
        events = self.events() if events is None else events
        for event in reversed(events):
            if "order" in event:
                return event["order"]
        return None

    def settle(self, mark, wanted, timeout=3.0, grace=0.15, poll=0.03, sleep=time.sleep, clock=time.monotonic):
        """Wait until `wanted` tap and state events have been logged since `mark`, then wait
        `grace` more seconds so a duplicate, late input would show up too. Returns the events."""
        deadline = clock() + timeout
        events = self.since(mark)
        while len([e for e in events if e.get("event") in ("tap", "state")]) < wanted and clock() < deadline:
            sleep(poll)
            events = self.since(mark)
        if grace:
            sleep(grace)
            events = self.since(mark)
        return events
