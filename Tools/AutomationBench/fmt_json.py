#!/usr/bin/env python3
"""Rewrite a JSON data file with short objects and lists on one line: `fmt_json.py workloads.json`."""
import json
import sys


def dump(node, indent=0, width=118):
    flat = json.dumps(node, ensure_ascii=False)
    if len(flat) + indent <= width or not isinstance(node, (dict, list)):
        return flat
    pad = " " * (indent + 2)
    if isinstance(node, list):
        return "[\n" + ",\n".join(pad + dump(v, indent + 2) for v in node) + "\n" + " " * indent + "]"
    return "{\n" + ",\n".join(f"{pad}{json.dumps(k)}: {dump(v, indent + 2)}" for k, v in node.items()) + "\n" + " " * indent + "}"


for path in sys.argv[1:]:
    with open(path) as stream:
        data = json.load(stream)
    with open(path, "w") as stream:
        stream.write(dump(data) + "\n")
