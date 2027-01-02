#!/usr/bin/env python3
"""A single fake launcher installation. All state lives beside this copied script."""
import json
import os
import struct
import sys
import time
import zlib
from pathlib import Path

root = Path(__file__).resolve().parent
args = sys.argv[1:]
assert not any(key.startswith("TETHER_") for key in os.environ)
fault = (root / "fault").read_text() if (root / "fault").exists() else ""
with (root / "events").open("a") as log:
    print(json.dumps(args), file=log)


def phone(folder):
    return dict(id=folder.name, name=(folder / "name").read_text(), path=str(folder),
                model="iPhone 17 Pro", os="iOS 27.2", kind="simulator",
                state="running" if (folder / "running").exists() else "off",
                paused=False, hung=False, responsive=True, input="ready")


if args == ["device", "list", "--json"]:
    phones = [phone(d) for d in root.glob("device-a64-*")]
    if fault == "unreadable":
        sys.exit(1)
    if fault == "reject-path" and phones:
        phones[0]["id"] = "other"
    if fault == "duplicate" and phones:
        phones.append(phones[-1])
    print(json.dumps(dict(schema=2 if fault == "schema" else 1, phones=phones)))
elif args[:2] == ["device", "create"]:
    assert args[2:-1] == ["--model", "iPhone 17 Pro", "--os", "27.2"]
    assert args[-1].startswith("TetherTest-")
    folder = root / ("device-a64-" + args[-1].lower())
    if fault == "create-error":
        sys.exit(1)
    if fault.startswith("reject"):
        reason = {
            "reject-model": "--model one of: iPhone 16, iPhone 17",
            "reject-os": "--ios one of: 26.1, 27.0",
            "reject-build": "iOS 27.2 (27A1) does not support iPhone 17 Pro "
                            "(Apple's simulator refuses it too); --ios one of: 27B1",
            "reject-copy": "copying the base failed",
        }.get(fault, "iPhone 17 Pro needs a iOS runtime that supports it in runtimes/ "
                     "(x86sim runtime list ios, then fetch BUILD)")
        print("device create: " + reason, file=sys.stderr, flush=True)
        if fault == "reject-stall":
            (root / "pending").touch()
            time.sleep(15)
        if fault == "reject-extra":
            print("failed while copying", file=sys.stderr)
        if fault == "reject-code":
            sys.exit(2)
        if fault == "reject-signal":
            os.kill(os.getpid(), 15)
        if fault == "reject-schema":
            (root / "fault").write_text("schema")
        if fault == "reject-unreadable":
            (root / "fault").write_text("unreadable")
        if fault == "reject-output":
            print(folder)
        if fault in ("reject-mismatch", "reject-path"):
            folder.mkdir()
            (folder / "name").write_text("Other")
        sys.exit(1)
    folder.mkdir()
    (folder / "name").write_text(args[-1])
    print(folder)
elif args[:2] == ["device", "delete"]:
    folder = Path(args[2])
    assert folder.parent == root and args[3:] == ["--stop"]
    assert phone(folder)["name"].startswith("TetherTest-")
    if fault != "keep":
        for item in folder.iterdir():
            item.unlink()
        folder.rmdir()
else:
    assert args[0] == "--phone"
    folder = Path(args[1])
    assert folder.parent == root
    name = phone(folder)["name"]
    assert name.startswith("TetherTest-")
    installed = folder / "installed"
    launched = folder / "launched"
    bundle = "com.example.notes"
    command, rest = args[2], args[3:]
    if fault == "stall-" + command:
        (root / "pending").touch()
        time.sleep(15)
        sys.exit(1)
    if command == "start":
        assert not (folder / "tapped").exists() and not installed.exists()
        (folder / "running").touch()
        sys.exit(1 if fault == "boot" else 0)
    assert (folder / "running").exists()
    if command == "wait":
        assert rest == ["home", "150"]
    elif command == "snapshot":
        assert rest == ["--json"]
        label = "Done" if (folder / "tapped").exists() else "Sign In"
        print(json.dumps(dict(schema=1, phone="Other" if fault == "wrong" else name,
                              screen=[100, 200], front=[bundle] if launched.exists() else ["SpringBoard"],
                              platform="ios",
                              rot=180 if fault == "rotated" else 0,
                              elements=[dict(role="button", label=label, id="button",
                                             frame=[10, 90, 60, 20])])))
    elif command == "screenshot":
        def chunk(kind, data):
            return (struct.pack(">I", len(data)) + kind + data
                    + struct.pack(">I", zlib.crc32(kind + data)))
        header = struct.pack(">IIBBBBB", 200, 400, 8, 2, 0, 0, 0)
        png = b"\x89PNG\r\n\x1a\n" + chunk(b"IHDR", header)
        if fault != "truncated":
            png += chunk(b"IDAT", zlib.compress(bytes(601 * 400))) + chunk(b"IEND", b"")
        Path(rest[0]).write_bytes(png)
    elif command == "tap":
        assert rest == ["40,100", "--after", "none"]
        (folder / "tapped").touch()
    elif command == "type":
        assert rest in (["Hello world", "--after", "none"], ["phone", "--after", "none"])
    elif command == "key":
        assert rest == ["0x2d", "--after", "none"]
    elif command == "swipe":
        assert rest == ["40,100", "70,90", "250", "--after", "none"]
    elif command == "listapps":
        assert rest == ["--json"]
        apps = {bundle: {"CFBundleDisplayName": "Demo", "ApplicationType": "User"}}
        print(json.dumps(dict(schema=1, phone=name, apps=apps if installed.exists() else {})))
    elif command == "launch":
        assert installed.exists() and rest in ([bundle], ["--terminate-running-process", bundle])
        launched.touch()
    elif command == "install":
        app = Path(rest[0])
        if app.is_file():
            import zipfile
            with zipfile.ZipFile(app) as archive:
                assert app.suffix == ".ipa"
                assert b"com.example.notes" in archive.read("Payload/Notes.app/Info.plist")
                assert archive.read("Payload/Notes.app/Notes").startswith(b"\xcf\xfa\xed\xfe")
        else:
            assert app.is_dir() and app.suffix == ".app"
        installed.touch()
    elif command == "terminate":
        assert rest == [bundle]
        launched.unlink()
    elif command == "uninstall":
        assert rest == [bundle]
        installed.unlink()
    else:
        raise ValueError(command)
