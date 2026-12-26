"""Run one sample of a workload against a backend and check it against ground truth.

A *sample* is: bring the app to the workload's start screen and bind refs (untimed), run the timed
calls, wait for the fixture's own log to settle, then verify the responses and the log. Only the
timed calls count towards the time. Everything that went wrong is returned as a `Failure`.
"""

import copy
import re
import time

from . import verify
from .verify import Failure, Selectors, check_log, check_ui, elements_of
from .webdriver import DriverError, elements_from_source

TEMPLATE = re.compile(r"\{([a-z_]+)(?::([A-Za-z0-9_]+)(?:\+(\d+))?)?\}")
FULL_TEMPLATE = re.compile(r"^\{([a-z_]+)(?::([A-Za-z0-9_]+)(?:\+(\d+))?)?\}$")


class Context:
    """What a sample knows when it starts: the log as it was, bound refs, the app's vocabulary."""

    def __init__(self, app, log, selectors, defaults, platform_values, device=None):
        self.app = app
        self.log = log
        self.selectors = selectors
        self.defaults = defaults
        self.platform_values = platform_values
        self.device = device
        self.events = []
        self.refs = {}
        self.elements = None

    def start_sample(self):
        # The app's counters and state restart at each launch, so only this launch's events count.
        events = self.log.events()
        last_launch = max((i for i, e in enumerate(events) if e.get("event") == "launch"), default=-1)
        self.events = events[last_launch + 1:]
        self.refs = {}
        self.elements = None

    # Template values -----------------------------------------------------------------------
    def _count(self, control):
        return sum(1 for e in self.events if e.get("event") == "tap" and e.get("control") == control)

    def _flag(self):
        for event in reversed(self.events):
            if event.get("control") == "sw_flag" and "value" in event:
                return bool(event["value"])
        return False

    def _order(self):
        for event in reversed(self.events):
            if "order" in event:
                return list(event["order"])
        return list(self.defaults.get("names", ["Alpha", "Bravo", "Charlie", "Delta", "Echo"]))

    def value(self, name, control, plus):
        if name == "next":
            return str(self._count(control) + 1 + int(plus or 0))
        if name == "flag_value":
            return self.platform_values["on" if not self._flag() else "off"]
        if name == "flag_bool":
            return not self._flag()
        if name == "flag_status":
            return "Flag on" if not self._flag() else "Flag off"
        if name == "order_after_reverse":
            return list(reversed(self._order()))
        raise KeyError(name)

    def expand(self, node):
        """Fill `{next:CONTROL}` style templates and `$name` defaults anywhere in a JSON value."""
        if isinstance(node, str):
            if node.startswith("$") and node[1:] in self.defaults:
                return copy.deepcopy(self.defaults[node[1:]])
            full = FULL_TEMPLATE.match(node)
            if full:
                value = self.value(*full.groups())
                if not isinstance(value, str):
                    return value
            return TEMPLATE.sub(lambda m: str(self.value(*m.groups())), node)
        if isinstance(node, list):
            return [self.expand(item) for item in node]
        if isinstance(node, dict):
            return {key: self.expand(value) for key, value in node.items()}
        return node

    def bind_refs(self, elements):
        """Remember each known control's ref from a response that carried refs."""
        if not elements:
            return
        known = set(self.defaults.get("controls", []))
        for control in known:
            found = self.selectors.matches(elements, control)
            if found and found[0].get("ref"):
                self.refs[control] = found[0]["ref"]


class Outcome:
    """The timed calls of one sample."""

    def __init__(self):
        self.elapsed_ms = 0.0
        self.calls = 0
        self.errors = []
        self.texts = []
        self.elements = []  # per call: a list of elements or None
        self.sizes = 0
        self.refused = False

    @property
    def last_text(self):
        return self.texts[-1] if self.texts else ""

    def last_elements(self):
        for elements in reversed(self.elements):
            if elements is not None:
                return elements
        return None


class McpBackend:
    kind = "mcp"

    def __init__(self, client, selectors):
        self.client = client
        self.selectors = selectors
        self.equivalent_note = None

    def args_for(self, step, ctx):
        args = {k: v for k, v in self.selectors.qualify(ctx.expand(step.get("args", {}))).items() if v is not None}
        target = step.get("target")
        problems = []
        if target:
            control, by = target["control"], target["by"]
            if by == "ref":
                if control in ctx.refs:
                    args["ref"] = ctx.refs[control]
                else:
                    problems.append(Failure("missing", f"no ref for {control}"))
            elif by == "label":
                args["label"] = self.selectors.label(control)
            else:
                key, value = self.selectors.key(control)
                args[key] = value
        wait = step.get("wait_for")
        if wait:
            wait = dict(self.selectors.qualify(ctx.expand(wait)))
            control = wait.pop("control", None)
            if control:
                key, value = self.selectors.key(control)
                wait[key] = value
            args["wait_for"] = wait
        # A returned screen is text unless asked otherwise, and the checks read its elements.
        if args.get("return_ui"):
            asks = args["steps"][-1].setdefault("arguments", {}) if step["tool"] == "batch" else args
            asks.setdefault("format", "json")
        return args, problems

    def run(self, steps, ctx, timed=True):
        outcome = Outcome()
        for step in steps:
            args, problems = self.args_for(step, ctx)
            if problems:
                outcome.errors.extend(problems)
                break
            result = self.client.tool(step["tool"], **args)
            outcome.elapsed_ms += result.elapsed_ms
            outcome.calls += 1
            outcome.sizes += result.size
            outcome.texts.append(result.text)
            elements = elements_of(result.data)
            outcome.elements.append(elements)
            ctx.bind_refs(elements)
            if result.is_error:
                outcome.errors.append(Failure("error", f"{step['tool']}: {result.text[:200]}"))
                outcome.refused = True
                break
        return outcome

    def tap_control(self, control, ctx, wait=None):
        key, value = self.selectors.key(control)
        args = {key: value}
        if wait:
            args["wait_for"] = {self.selectors.key(wait["control"])[0]: self.selectors.key(wait["control"])[1],
                                **{k: v for k, v in wait.items() if k != "control"}}
        return not self.client.tool("tap", **args).is_error


class DriverBackend:
    """The same workloads through a WebDriver session. Each workload's `driver` entry says which
    requests make an equivalent; work that is not equivalent is labelled in the results."""

    kind = "driver"
    # The workloads name an element's attributes as Tether's UI does. UiAutomator2 has no `label`:
    # the text a view shows is its `text`.
    ATTRIBUTES = {"android": {"label": "text"}}

    def __init__(self, client, selectors, platform="ios", mobile_tap=False):
        self.client = client
        self.selectors = selectors
        self.attributes = self.ATTRIBUTES.get(platform, {})

    def locator(self, control, by=None, label=None):
        if by == "label":
            return label or self.selectors.label(control)
        return self.selectors.key(control)[1] if self.selectors.key(control)[0] == "identifier" else self.selectors.label(control)

    def run(self, steps, ctx, timed=True):
        outcome = Outcome()
        handles = ctx.__dict__.setdefault("driver_handles", {})
        start_total = time.perf_counter_ns()
        try:
            for step in steps:
                op = step["op"]
                control = step.get("control")
                if op == "find":
                    handles[control] = self.client.find(self.locator(control))
                elif op == "find_click":
                    handles[control] = self.client.find(self.locator(control, step.get("by"), step.get("label")))
                    self.client.click(handles[control])
                elif op == "find_click_label":
                    self.client.click(self.client.find(step["label"]))
                elif op == "click":
                    self.client.click(handles[control])
                elif op == "find_keys":
                    handle = self.client.find(self.locator(control))
                    self.client.call(handle + "/value", {"text": step["text"], "value": list(step["text"])})
                elif op == "wait_find":
                    deadline = time.monotonic() + 3
                    while True:
                        try:
                            handles[control] = self.client.find(self.locator(control))
                            break
                        except DriverError:
                            if time.monotonic() > deadline:
                                raise
                            time.sleep(0.01)
                elif op == "wait_label":
                    deadline = time.monotonic() + 5
                    while True:
                        try:
                            self.client.find(step["label"])
                            break
                        except DriverError:
                            if time.monotonic() > deadline:
                                raise
                            time.sleep(0.01)
                elif op == "wait_attr":
                    expected = ctx.expand(step["equals"])
                    attribute = self.attributes.get(step["attr"], step["attr"])
                    if control not in handles:
                        handles[control] = self.client.find(self.locator(control))
                    if not self.client.wait_attribute(handles[control], attribute, expected):
                        outcome.errors.append(Failure("stale", f"{control}.{attribute} never became {expected!r}"))
                elif op == "source":
                    page = self.client.source()
                    outcome.texts.append(page)
                    outcome.elements.append(elements_from_source(page))
                elif op == "scroll_to":
                    self.client.call("/execute/sync", {"script": "mobile: scroll", "args": [{
                        "elementId": self.client.find(self.locator(control))[len("/element/"):],
                        "name": step["target"], "toVisible": True}]})
                else:
                    raise DriverError(f"unknown driver op {op}")
                outcome.calls += 1
        except DriverError as error:
            outcome.errors.append(Failure("error", f"driver: {str(error)[:200]}"))
            outcome.refused = True
        outcome.elapsed_ms = (time.perf_counter_ns() - start_total) / 1e6
        return outcome

    def tap_control(self, control, ctx, wait=None):
        try:
            self.client.click(self.client.find(self.locator(control)))
            return True
        except DriverError:
            return False


def screen_ids(screens, name):
    return screens.get(name, {})


def ensure_screen(backend, ctx, screens, start, timeout=4.0, sleep=time.sleep):
    """Navigate the fixture to `start` through the backend; returns False if it cannot."""
    def current():
        return ctx.log.current_screen()

    deadline = time.monotonic() + timeout
    for _ in range(4):
        screen = current()
        if screen == start:
            return True
        if screen != "home":
            close = screens.get(screen, {}).get("close")
            if close is None or not backend.tap_control(close, ctx):
                return False
            _wait_screen(ctx, "home", deadline, sleep)
            screen = current()
        if start != "home" and screen == "home":
            opener = screens.get(start, {}).get("open")
            if opener is None or not backend.tap_control(opener, ctx):
                return False
            _wait_screen(ctx, start, deadline, sleep)
    return current() == start


def _wait_screen(ctx, wanted, deadline, sleep):
    while ctx.log.current_screen() != wanted and time.monotonic() < deadline:
        sleep(0.03)
    sleep(0.2)  # let the transition finish before the next input


def expected_event_count(patterns):
    return len([p for p in patterns if p["event"] in ("tap", "state")])


def verify_sample(workload, outcome, ctx, log_mark, refs=True):
    """All failures of one sample: call errors, the event log and the responses. A WebDriver server
    holds element handles instead of refs (`refs=False`), so its responses are not checked for refs."""
    expect = workload.get("expect", {})
    failures = list(outcome.errors)
    refusal_ok = expect.get("errors_ok_when_no_input") and outcome.refused
    if refusal_ok:
        failures = [f for f in failures if f.kind != "error"]
    if "log" in expect or "log_any_of" in expect:
        if "log_any_of" in expect:
            alternatives = [ctx.expand(a) for a in expect["log_any_of"]]
            wanted = 0 if refusal_ok else max(expected_event_count(a) for a in alternatives)
        else:
            alternatives = [ctx.expand(expect["log"])]
            wanted = expected_event_count(alternatives[0])
        events = ctx.log.settle(log_mark, wanted)
        results = [check_log(events, a) for a in alternatives]
        if not any(not r for r in results):
            failures.extend(min(results, key=len))
        if refusal_ok and any(e.get("event") == "tap" for e in events) and outcome.refused:
            failures.append(Failure("wrong_hit", "the call reported an error but an input arrived"))
    if "screen" in expect:
        screen = ctx.log.current_screen()
        if screen != expect["screen"]:
            failures.append(Failure("state", f"fixture shows screen {screen!r}, expected {expect['screen']!r}"))
    response = expect.get("response")
    if response and not outcome.refused:
        for needle in ctx.expand(response.get("contains", [])):
            if needle not in outcome.last_text:
                failures.append(Failure("stale", f"response does not contain {needle!r}"))
    if "ui" in expect and not outcome.refused:
        spec = ctx.expand(expect["ui"])
        if not refs:
            spec.pop("unique_refs", None)
        failures.extend(check_ui(outcome.last_elements(), spec, ctx.selectors))
    for index, spec in expect.get("ui_at", {}).items():
        if outcome.refused and int(index) >= len(outcome.elements):
            continue
        spec = ctx.expand(spec)
        if not refs:
            spec.pop("unique_refs", None)
        elements = outcome.elements[int(index)] if int(index) < len(outcome.elements) else None
        if "order_items" in spec:
            names = spec.pop("order_items")
            spec["order"] = [f"item_{n}" for n in names]
        failures.extend(check_ui(elements, spec, ctx.selectors))
    return failures
