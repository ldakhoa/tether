#!/usr/bin/env python3
"""A made-up x86sim installation with a few devices. All state lives beside the link this runs through:
`events` is every command it got, and a folder is a device while its `name` file exists."""
import json
import os
import plistlib
import socket
import struct
import subprocess
import sys
import zlib
from pathlib import Path

root = Path(__file__).parent.resolve()
args = sys.argv[1:]


def listen(folder):
    """The input socket of a running device. `input` keeps every line, and a finger that lifts taps."""
    (folder / "data").mkdir(exist_ok=True)
    server = socket.socket(socket.AF_UNIX)
    # A socket's path may be 107 bytes long, and a test's folder can be deeper than that.
    os.chdir(folder / "data")
    Path("simhid.sock").unlink(missing_ok=True)
    server.bind("simhid.sock")
    server.listen()
    print("ready", flush=True)
    sys.stdout = open(os.devnull, "w")
    os.close(1)
    server.settimeout(0.2)
    while (folder / "running").exists():
        try:
            peer, _ = server.accept()
        except TimeoutError:
            continue
        with peer, peer.makefile("rb") as lines:
            peer.settimeout(5)
            for line in lines:
                if line.startswith(b"touch up"):
                    Path("../tapped").touch()
                with Path("../input").open("ab") as log:
                    log.write(line)


if args[:1] == ["--listen"]:
    sys.exit(listen(Path(args[1])))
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


# The ones made since, each with the name of its folder.
made = root / "made"
DEVICES += [tuple(row) for row in json.loads(made.read_text())] if made.exists() else []


def flag(name):
    return (root / name).exists()


def listed():
    for slug, name, model, os_name, kind in DEVICES:
        folder = root / ("device-a64-" + slug)
        if (root / "deleted").exists() and folder.name in (root / "deleted").read_text():
            continue
        folder.mkdir(exist_ok=True)
        if (folder / "name").exists():
            name = (folder / "name").read_text().strip()
        yield dict(id=folder.name, name=name, path=str(folder), model=model, os=os_name, kind=kind,
                   state="running" if (folder / "running").exists() else "off",
                   paused=flag("paused"), hung=False, responsive=True, input="ready")


if args == ["device", "list", "--json"]:
    print(json.dumps(dict(schema=1, phones=list(listed()))))
    sys.exit()



def make(name, model, system):
    """A new device, off. Prints its folder."""
    slug = name.lower().replace(" ", "-")
    folder = root / ("device-a64-" + slug)
    if folder.exists():
        sys.exit(f"device create: {folder} exists")
    folder.mkdir()
    rows = json.loads(made.read_text()) if made.exists() else []
    made.write_text(json.dumps([*rows, (slug, name, model, system, "simulator")]))
    print(folder)


if args == ["device", "models"]:
    for name, identifier, screen in [("iPhone 17 Pro", "iPhone18,1", "1206x2622 @3x"),
                                     ("iPad Air 11-inch (M4)", "iPad16,9", "1640x2360 @2x"),
                                     ("Apple TV 4K", "AppleTV14,1", "3840x2160 @2x  tvOS")]:
        print(f"{name:34} {identifier:12} {screen}")
    sys.exit()
if args == ["device", "runtimes"]:
    if not flag("no-runtimes"):
        print("iOS      26.3   23D127     ios-26.3-23D127-arm64")
        print("iOS      27.2   24B8117    ios-27.2-24B8117-arm64")
    sys.exit()
if args[:3] == ["device", "create", "--model"]:
    os_name = args[5].split("-")[1] if args[4] == "--os" else "27.2"
    make(args[-1], args[3], "iOS " + os_name)
    sys.exit()
if args[:2] == ["device", "delete"]:
    folder = Path(args[2])
    assert len(args) == 3 and folder.parent == root and not (folder / "running").exists()
    with (root / "deleted").open("a") as log:
        print(folder.name, file=log)
    sys.exit()

assert args[0] == "--phone"
folder = Path(args[1])
name = next(d["name"] for d in listed() if d["path"] == str(folder))
command, rest = args[2], args[3:]
APP = "com.example.notes"
OUTSIDE = "/Volumes/SystemRoot"
data = folder / "data"


def remembered(key, *value):
    """What the device remembers under `key`, after changing it to `value` if there is one."""
    file = folder / "memory"
    memory = json.loads(file.read_text()) if file.exists() else {}
    if value:
        memory[key] = value[0]
        file.write_text(json.dumps(memory))
    return memory.get(key)


def container(kind):
    path = data / "Containers" / kind
    (path / "Library/Preferences").mkdir(parents=True, exist_ok=True)
    return path


def preferences(domain):
    """The file of a domain: one of an app is named by its path, without the extension."""
    if domain.startswith("/"):
        assert domain.startswith(OUTSIDE), domain
        return Path(domain.removeprefix(OUTSIDE) + ".plist")
    folder = data / "Library/Preferences"
    folder.mkdir(parents=True, exist_ok=True)
    return folder / (domain + ".plist")


def defaults(action, domain, *more):
    file = preferences(domain)
    saved = plistlib.loads(file.read_bytes()) if file.exists() else {}
    if action == "export":
        assert more == ("-",)
        sys.stdout.buffer.write(plistlib.dumps(saved))
        return
    if action == "write":
        key, kind, value = more
        assert kind == "-bool"
        saved[key] = value == "true"
    elif action == "import":
        saved.update(plistlib.loads(Path(more[0].removeprefix(OUTSIDE)).read_bytes()))
    elif action == "delete":
        del saved[more[0]]
    else:
        sys.exit("unknown action " + action)
    file.write_bytes(plistlib.dumps(saved))


def spawn(program, *rest):
    """A program of the device's own system."""
    if program == "defaults":
        defaults(*rest)
    elif program == "notifyutil" and rest[0] == "-g":
        print(rest[1], remembered(rest[1]) or 0)
    elif program == "notifyutil":
        if rest[0] == "-s":
            remembered(rest[1], int(rest[2]))
            rest = rest[3:]
        assert rest[::2] == ("-p",) * (len(rest) // 2)
    elif program == "log":
        assert rest[:3] == ("show", "--style", "ndjson"), rest
        print("Filtering the log data")
        for second, message in enumerate(["first", "second", "third"]):
            print(json.dumps(dict(eventType="logEvent", messageType="Default", processID=7, subsystem="",
                                  timestamp=f"2026-12-03 21:57:1{second}.000000+0800", category="",
                                  processImagePath="/x/Notes", eventMessage=message)))
    else:
        sys.exit("unknown program " + program)


def control():
    """Everything besides the screen. Returns whether there is such a command."""
    if command == "ui" and rest == ["--json"]:
        print(json.dumps(dict(appearance=remembered("appearance") or "light",
                              content_size=remembered("content_size") or "large",
                              increase_contrast=remembered("increase_contrast") or "disabled",
                              reduce_transparency="disabled", reduce_motion="unsupported")))
    elif command == "ui":
        remembered(*rest)
    elif command == "spawn":
        spawn(*rest)
    elif command == "pbcopy":
        remembered("clipboard", sys.stdin.read())
    elif command == "pbpaste":
        print(remembered("clipboard") or "", end="")
    elif command == "locale" and rest:
        assert rest[0] == "--language" and rest[2] == "--locale", rest
        remembered("locale", [rest[1], rest[3]])
    elif command == "locale":
        language, region = remembered("locale") or ["en-VN,vi-VN", "en_VN"]
        print(f"languages: {language}\nlocale: {region}")
    elif command == "timezone":
        if rest:
            remembered("zone", None if rest[0] == "host" else rest[0])
        print(f"{remembered('zone')} (this device's)" if remembered("zone") else "Etc/UTC (the host's)")
    elif command == "biometric":
        assert rest[1] in ("face", "touch")
        if rest[0].endswith("enroll"):
            remembered("com.apple.BiometricKit.enrollmentChanged", int(rest[0] == "enroll"))
    elif command == "get_app_container":
        app, kind = rest
        if app != APP:
            sys.exit(f"x86sim get_app_container: {app} is not installed")
        if kind == "groups":
            print(f"group.{APP}\t{container('group')}")
        else:
            print(container("group" if kind.startswith("group.") else kind))
    elif command == "launch":
        print(f"{APP}: 412")
    elif command == "record" and rest[0] == "start":
        assert rest[2] == "--max"
        if remembered("movie"):
            sys.exit(f"{name} is already being recorded into {remembered('movie')}: stop it first")
        Path(rest[1]).write_bytes(b"movie")
        print(json.dumps(dict(schema=1, phone=name, recording=True, path=remembered("movie", rest[1]))))
    elif command == "record":
        movie = remembered("movie")
        if rest == ["stop"]:
            if not movie:
                sys.exit(f"{name} is not being recorded (sim_record_video action=start)")
            remembered("movie", None)
        print(json.dumps(dict(schema=1, phone=name, recording=rest == ["status"] and bool(movie), path=movie)))
    elif command == "app-state":
        print(json.dumps(dict(schema=1, phone=name, apps=[dict(bundle_id=APP, installed=True)])))
    elif command == "privacy" and rest[1] == "siri":
        sys.exit("x86sim privacy: TCC refused kTCCServiceSiri for " + rest[2])
    elif command == "push":
        remembered("push", json.loads(Path(rest[1]).read_text()))
    elif command == "install_app_data":
        package = Path(rest[0])
        assert plistlib.loads((package / "AppDataInfo.plist").read_bytes()) == {"CFBundleIdentifier": APP}
        assert list((package / "AppData").iterdir()) == []
    else:
        return command in ("location", "status_bar", "addmedia", "openurl", "keychain", "memwarn", "keyboard",
                           "privacy", "terminate")
    return True


if command == "start":
    (folder / "running").touch()
    device = subprocess.Popen([sys.executable, __file__, "--listen", folder], start_new_session=True,
                              stdin=subprocess.DEVNULL, stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    device.stdout.readline()
    sys.exit()
if command in ("erase", "clone"):
    assert not (folder / "running").exists()
    if command == "clone":
        make(rest[0], "iPhone 17 Pro", "iOS 27.2")
    else:
        (folder / "memory").unlink(missing_ok=True)
    sys.exit()
assert (folder / "running").exists()
if command == "stop":
    (folder / "running").unlink()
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
elif not control():
    sys.exit("unknown command " + command)
