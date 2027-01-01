#!/usr/bin/env python3
"""A made-up x86sim installation with a few devices. All state lives beside the link this runs through:
`events` is every command it got, and a folder is a device while its `name` file exists."""
import json
import os
import struct
import sys
import zlib
from pathlib import Path

root = Path(__file__).parent.resolve()
args = sys.argv[1:]
assert not any(key.startswith("TETHER_") for key in os.environ)
with (root / "events").open("a") as log:
    print(json.dumps(args), file=log)

DEVICES = [
    ("work", "Work", "iPhone 17 Pro", "iOS 27.2", "simulator"),
    ("tablet", "Tablet", "iPad Air", "iOS 27.2", "simulator"),
    ("watch", "Wrist", "Apple Watch Series 11", "watchOS 27.2", "simulator"),
    ("machine", "Machine", "iPhone", "iOS 27.2", "machine"),
    # A Fleet worker's: somebody else holds it.
    ("tethertest-0123456789abc", "TetherTest-0123456789abc", "iPhone 17 Pro", "iOS 27.2", "simulator"),
]


def flag(name):
    return (root / name).exists()


def listed():
    for slug, name, model, os_name, kind in DEVICES:
        folder = root / ("device-a64-" + slug)
        folder.mkdir(exist_ok=True)
        yield dict(id=folder.name, name=name, path=str(folder), model=model, os=os_name, kind=kind,
                   state="running" if (folder / "running").exists() else "off",
                   paused=flag("paused"), hung=False, responsive=True, input="ready")


if args == ["device", "list", "--json"]:
    print(json.dumps(dict(schema=1, phones=list(listed()))))
    sys.exit()

assert args[0] == "--phone"
folder = Path(args[1])
name = next(d["name"] for d in listed() if d["path"] == str(folder))
command, rest = args[2], args[3:]
if command == "start":
    (folder / "running").touch()
    sys.exit()
assert (folder / "running").exists()
if command == "stop":
    (folder / "running").unlink()
    if flag("replace-on-stop"):
        folder.rename(root / "retired")
        folder.mkdir()
elif command == "wait":
    assert rest == ["home", "150"]
elif command == "snapshot":
    assert rest == ["--json"]
    label = "Done" if (folder / "tapped").exists() else "Sign In"
    print(json.dumps(dict(schema=1, phone=name, platform="ios", rot=0, screen=[100, 200],
                          front=["SpringBoard"],
                          elements=[dict(role="button", label=label, id="button",
                                         frame=[10, 90, 60, 20])])))
elif command == "screenshot":
    def chunk(kind, data):
        return struct.pack(">I", len(data)) + kind + data + struct.pack(">I", zlib.crc32(kind + data))
    header = struct.pack(">IIBBBBB", 200, 400, 8, 2, 0, 0, 0)
    Path(rest[0]).write_bytes(b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
                              + chunk(b"IDAT", zlib.compress(bytes(601 * 400))) + chunk(b"IEND", b""))
elif command == "tap":
    assert rest == ["40,100", "--after", "none"]
    (folder / "tapped").touch()
elif command in ("type", "key"):
    assert len(rest) == 3 and not rest[0].startswith("-") and rest[1:] == ["--after", "none"]
elif command in ("home", "lock", "appswitcher"):
    assert rest == []
elif command == "button":
    assert rest in (["volup"], ["voldown"], ["siri"])
elif command == "listapps":
    assert rest == ["--json"]
    print(json.dumps(dict(schema=1, phone=name, apps={})))
else:
    sys.exit("unknown command " + command)
