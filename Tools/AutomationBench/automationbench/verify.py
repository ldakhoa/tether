"""Checks a response and the fixture's event log against what the workload expects.

A failed check is a `Failure(kind, detail)`; kinds are counted and reported per workload, never
dropped:

- `error`: the call itself failed (tool error, transport, timeout, no response).
- `wrong_hit`: the log shows a control that should not have fired, one that fired more or less
  often than expected (a double tap is a duplicate hit, a lost one a missing hit), or in the wrong
  order.
- `state`: the control fired but the screen did not reach the logged state expected.
- `stale`: a response shows an old value where a new one was required, or an obsolete element.
- `missing`: an expected element is not in the response.
- `duplicate`: an element that should appear once appears more than once.
- `exposed`: a native control a web overlay covers is still in the response.
- `order`: elements are not in the order the fixture shows them.
- `refs`: an element has no ref, or two elements share one.
"""

from collections import Counter, namedtuple

Failure = namedtuple("Failure", "kind detail")

KINDS = ("error", "wrong_hit", "state", "stale", "missing", "duplicate", "exposed", "order", "refs")


def elements_of(data):
    """The UI elements a tool result carries: `return_ui` snapshots, `describe_ui` and batches."""
    if not isinstance(data, dict):
        return None
    for path in (("ui", "elements"), ("elements",), ("final", "ui", "elements"), ("snapshot", "elements")):
        node = data
        for key in path:
            node = node.get(key) if isinstance(node, dict) else None
        if isinstance(node, list):
            return [e for e in node if isinstance(e, dict)]
    return None


class Selectors:
    """How each logical control is found in a response: by identifier, or by label where an app
    (a web page, a React Native view) does not carry the fixture's identifiers."""

    def __init__(self, labels=None, overrides=None, id_prefix=""):
        self.labels = labels or {}
        self.overrides = overrides or {}
        # Android's classic views report a resource id as `package:id/name`; Compose test tags and the
        # iOS identifiers are bare names. The prefix turns the fixture's name into what the app reports.
        self.id_prefix = id_prefix

    def qualify(self, value):
        """The same arguments with every `identifier` given the app's prefix (nested ones too)."""
        if not self.id_prefix:
            return value
        if isinstance(value, dict):
            return {k: (self.id_prefix + v if k == "identifier" and isinstance(v, str) else self.qualify(v))
                    for k, v in value.items()}
        if isinstance(value, list):
            return [self.qualify(v) for v in value]
        return value

    def key(self, control):
        """`("identifier", "btn_now")` or `("label", "Web apply now")`."""
        override = self.overrides.get(control)
        if override:
            return next(iter(override.items()))
        return ("identifier", self.id_prefix + control)

    def label(self, control):
        override = self.overrides.get(control)
        if override and "label" in override:
            return override["label"]
        return self.labels.get(control, control)

    def matches(self, elements, control):
        key, value = self.key(control)
        return [e for e in elements if e.get(key) == value]


def _text(element, field="label"):
    value = element.get(field)
    return "" if value is None else str(value)


def check_log(events, expected):
    """Compare the taps and states logged since the call with the expected ones, in order."""
    relevant = [e for e in events if e.get("event") in ("tap", "state")]
    failures = []
    want_taps = [p["control"] for p in expected if p["event"] == "tap"]
    got_taps = [e.get("control") for e in relevant if e["event"] == "tap"]
    want, got = Counter(want_taps), Counter(got_taps)
    for control in sorted(set(want) | set(got), key=str):
        if got[control] > want[control]:
            if want[control] == 0:
                failures.append(Failure("wrong_hit", f"unexpected tap on {control}"))
            else:
                failures.append(Failure("wrong_hit", f"{control} fired {got[control]} times, expected {want[control]}"))
        elif got[control] < want[control]:
            failures.append(Failure("wrong_hit", f"{control} fired {got[control]} times, expected {want[control]}"))
    if not failures and want_taps != got_taps:
        failures.append(Failure("wrong_hit", f"taps in order {got_taps}, expected {want_taps}"))
    states = [e for e in relevant if e["event"] == "state"]
    cursor = 0
    for pattern in (p for p in expected if p["event"] == "state"):
        fields = {k: v for k, v in pattern.items() if k not in ("event",)}
        for index in range(cursor, len(states)):
            if all(states[index].get(k) == v for k, v in fields.items()):
                cursor = index + 1
                break
        else:
            seen = [{k: s.get(k) for k in fields} for s in states]
            failures.append(Failure("state", f"never reached {fields}, saw {seen}"))
    return failures


def check_ui(elements, spec, selectors):
    """Check one response's elements against a spec; see the workload files for each key."""
    if elements is None:
        return [Failure("missing", "the response carried no UI elements")]
    failures = []
    for control in spec.get("present", []):
        found = selectors.matches(elements, control)
        if not found:
            failures.append(Failure("missing", f"{control} is not in the response"))
        elif len(found) > 1:
            failures.append(Failure("duplicate", f"{control} appears {len(found)} times"))
    labels = Counter(_text(e) for e in elements)
    for label in spec.get("present_labels", []):
        if labels[label] == 0:
            failures.append(Failure("missing", f"label {label!r} is not in the response"))
        elif labels[label] > 1:
            failures.append(Failure("duplicate", f"label {label!r} appears {labels[label]} times"))
    for label, count in spec.get("label_count", {}).items():
        if labels[label] < count:
            failures.append(Failure("missing", f"label {label!r} appears {labels[label]} times, expected {count}"))
        elif labels[label] > count:
            failures.append(Failure("duplicate", f"label {label!r} appears {labels[label]} times, expected {count}"))
    for control, wanted in spec.get("values", {}).items():
        found = selectors.matches(elements, control)
        if not found:
            failures.append(Failure("missing", f"{control} is not in the response"))
            continue
        choices = wanted if isinstance(wanted, list) else [wanted]
        if _text(found[0]) not in choices:
            failures.append(Failure("stale", f"{control} reads {_text(found[0])!r}, expected {choices}"))
    for control, wanted in spec.get("value_fields", {}).items():
        found = selectors.matches(elements, control)
        if not found:
            failures.append(Failure("missing", f"{control} is not in the response"))
            continue
        choices = wanted if isinstance(wanted, list) else [wanted]
        if _text(found[0], "value") not in [str(c) for c in choices]:
            failures.append(Failure("stale", f"{control} value is {_text(found[0], 'value')!r}, expected {choices}"))
    for control, wanted in spec.get("enabled", {}).items():
        found = selectors.matches(elements, control)
        if found and bool(found[0].get("enabled", True)) != wanted:
            failures.append(Failure("stale", f"{control} enabled is {found[0].get('enabled')}, expected {wanted}"))
    for control in spec.get("absent", []):
        if selectors.matches(elements, control):
            failures.append(Failure("exposed", f"{control} is in the response although it is covered"))
    for label in spec.get("absent_labels", []):
        if labels[label]:
            failures.append(Failure("stale", f"obsolete label {label!r} is still in the response"))
    if spec.get("unique_refs"):
        refs = [e.get("ref") for e in elements]
        if any(r in (None, "") for r in refs):
            failures.append(Failure("refs", f"{sum(1 for r in refs if r in (None, ''))} elements have no ref"))
        else:
            repeated = [r for r, n in Counter(refs).items() if n > 1]
            if repeated:
                failures.append(Failure("refs", f"refs shared by several elements: {repeated[:3]}"))
    if spec.get("order"):
        positions = []
        for control in spec["order"]:
            found = selectors.matches(elements, control)
            if found:
                positions.append((elements.index(found[0]), control))
        ordered = [c for _, c in sorted(positions)]
        if ordered != [c for c in spec["order"] if any(c == p[1] for p in positions)]:
            failures.append(Failure("order", f"elements appear as {ordered}, expected {spec['order']}"))
    return failures
