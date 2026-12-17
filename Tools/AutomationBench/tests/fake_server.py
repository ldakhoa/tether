#!/usr/bin/env python3
"""A fake MCP stdio server that behaves like the benchmark fixture's home screen, and can
misbehave on purpose. FAKE_LOG is the fixture's event log file; FAKE_MODE picks the fault:

  ok          correct answers
  stale       the returned UI still shows the old status
  swallowed   the tap is reported as done and the wait_for as matched, but never reaches the app
  duplicate   one control appears twice in the UI
  missing     a control is missing from the UI
  double_tap  every tap reaches the app twice
  wrong_hit   every tap reaches btn_later instead
  no_refs     the elements carry no refs
  same_refs   two elements share one ref
  exposed     a web overlay shows native controls through it
  late        the app updates its state 0.4 s after the tap and the server answers first
"""
import json
import os
import sys
import threading
import time

MODE = os.environ.get("FAKE_MODE", "ok")
LOG = os.environ["FAKE_LOG"]
HOME = [("status", None), ("btn_now", "Apply now"), ("btn_later", "Apply later"), ("sw_flag", "Notifications"),
        ("btn_moving", "Slide"), ("nav_details", "Open details"), ("nav_list", "Open list"),
        ("nav_dups", "Duplicates"), ("nav_reorder", "Reorder"), ("btn_sheet", "Open sheet")]
OVERLAY = ["Export options", "Document title", "Include footnotes", "Use portrait layout", "Include page numbers",
           "Page order", "Use color", "Paper size", "Awaiting confirmation", "Confirm export"]
status = {"text": "Ready"}
seq = [0]
refs = [0]
overlay = [False]


def log(**fields):
    seq[0] += 1
    with open(LOG, "a") as stream:
        stream.write(json.dumps({**fields, "seq": seq[0], "t": time.monotonic_ns()}) + "\n")


def events():
    out = []
    try:
        for line in open(LOG):
            out.append(json.loads(line))
    except FileNotFoundError:
        pass
    return out


def count(control):
    n = 0
    for e in events():
        if e.get("event") == "launch":
            n = 0
        elif e.get("event") == "tap" and e.get("control") == control:
            n += 1
    return n


def elements(stale_status=None):
    items = []
    if overlay[0]:
        for text in OVERLAY:
            items.append({"label": text, "role": "StaticText"})
        if MODE == "exposed":
            items += [{"identifier": c, "label": l or "", "role": "Button"} for c, l in HOME[1:3]]
    else:
        for identifier, label in HOME:
            if MODE == "missing" and identifier == "btn_later":
                continue
            text = label if label else (stale_status or status["text"])
            items.append({"identifier": identifier, "label": text, "role": "Button" if label else "StaticText"})
            if MODE == "duplicate" and identifier == "btn_now":
                items.append({"identifier": identifier, "label": text, "role": "Button"})
    for item in items:
        refs[0] += 1
        if MODE != "no_refs":
            item["ref"] = f"@e{refs[0]}"
    if MODE == "same_refs" and len(items) > 2:
        items[2]["ref"] = items[1]["ref"]
    return items


def press(control):
    n = count(control) + 1
    log(event="tap", control=control, n=n)
    if control == "btn_now":
        new = f"Now {n}"
    elif control == "btn_later":
        new = f"Later {n}"
    elif control == "btn_overlay":
        overlay[0] = True
        return None
    else:
        new = status["text"]
    if MODE == "late" and control == "btn_later":
        def finish():
            time.sleep(0.4)
            status["text"] = new
            log(event="state", control=control, status=new)
        threading.Thread(target=finish).start()
        return new
    status["text"] = new
    log(event="state", control=control, status=new)
    return new


def target_control(args):
    for key in ("identifier", "label", "ref"):
        if key in args:
            for identifier, label in HOME:
                if args[key] in (identifier, label):
                    return identifier
            if key == "ref":
                return "btn_now"
    return "btn_now"


def tool(name, args):
    if name == "describe_ui":
        return {"elements": elements()}
    if name == "tap":
        control = target_control(args)
        landed = "btn_later" if MODE == "wrong_hit" else control
        before = status["text"]
        if MODE != "swallowed":
            press(landed)
        if MODE == "double_tap":
            press(landed)
        reply = {"action": f"Tapped {control}"}
        if "wait_for" in args:
            wanted = args["wait_for"].get("label", "")
            if MODE == "late":
                time.sleep(0.5)
            reply["wait_for"] = f"matched {wanted}"
        if args.get("return_ui"):
            reply["ui"] = {"elements": elements(stale_status=before if MODE == "stale" else None)}
        return reply
    raise KeyError(name)


def main():
    for line in sys.stdin:
        request = json.loads(line)
        method = request.get("method")
        if "id" not in request:
            continue
        if method == "initialize":
            result = {"protocolVersion": "2025-06-18", "capabilities": {}, "serverInfo": {"name": "fake"}}
        elif method == "tools/call":
            try:
                body = tool(request["params"]["name"], request["params"]["arguments"])
                result = {"content": [{"type": "text", "text": json.dumps(body)}]}
            except KeyError as error:
                result = {"isError": True, "content": [{"type": "text", "text": f"unknown tool {error}"}]}
        else:
            result = {}
        sys.stdout.write(json.dumps({"jsonrpc": "2.0", "id": request["id"], "result": result}) + "\n")
        sys.stdout.flush()


main()
