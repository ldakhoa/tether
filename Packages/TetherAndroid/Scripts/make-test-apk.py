#!/usr/bin/env python3
"""Writes the small test apps the live tests install: Tests/TetherAndroidTests/Fixtures/TetherTestApp.apk
and, with --debuggable, TetherDebugApp.apk, the same app with android:debuggable="true" under another
package name, so `run-as` can open its data folder (the app files tools).

The app has no code (android:hasCode="false"). Its one activity is the framework's own
android.app.Activity, which shows an empty window titled "Tether Test", so it can be installed,
launched, stopped and uninstalled without a build toolchain. The manifest is written in Android's
binary XML here, and the APK is signed (JAR signing, SHA-256) with a throwaway key made by openssl.

    python3 Packages/TetherAndroid/Scripts/make-test-apk.py
    python3 Packages/TetherAndroid/Scripts/make-test-apk.py --debuggable
    python3 Packages/TetherAndroid/Scripts/make-test-apk.py --fleet NEW_FILE.apk
"""

import base64
import hashlib
import os
import struct
import subprocess
import sys
import tempfile
import zipfile

PACKAGE = "dev.tether.testapp"
DEBUG_PACKAGE = "dev.tether.testapp.debuggable"
ANDROID_NS = "http://schemas.android.com/apk/res/android"

# Framework attribute resource ids (android.R.attr).
ATTR = {
    "label": 0x01010001,
    "name": 0x01010003,
    "debuggable": 0x0101000F,
    "hasCode": 0x0101000C,
    "exported": 0x01010010,
    "minSdkVersion": 0x0101020C,
    "versionCode": 0x0101021B,
    "versionName": 0x0101021C,
    "targetSdkVersion": 0x01010270,
}

TYPE_STRING, TYPE_INT, TYPE_BOOL = 0x03, 0x10, 0x12

# (tag, [(attribute, value)], children). Attributes with an id are android: attributes.
def manifest(package, debuggable):
    application = [("label", "Tether Test"), ("hasCode", False)]
    if debuggable:
        application.insert(0, ("debuggable", True))
    return (
        "manifest",
        [("versionCode", 1), ("versionName", "1.0"), ("package", package)],
        [
            ("uses-sdk", [("minSdkVersion", 21), ("targetSdkVersion", 29)], []),
            (
                "application",
                application,
                [
                    (
                        "activity",
                        [("name", "android.app.Activity"), ("label", "Tether Test"), ("exported", True)],
                        [
                            (
                                "intent-filter",
                                [],
                                [
                                    ("action", [("name", "android.intent.action.MAIN")], []),
                                    ("category", [("name", "android.intent.category.LAUNCHER")], []),
                                ],
                            )
                        ],
                    )
                ],
            ),
        ],
    )


def binary_xml(root):
    # Attribute names with resource ids come first in the string pool, in the resource map's order.
    attr_names = sorted({name for name in walk_attr_names(root) if name in ATTR}, key=lambda n: ATTR[n])
    strings = list(attr_names)

    def index(text):
        if text not in strings:
            strings.append(text)
        return strings.index(text)

    for text in ("android", ANDROID_NS):
        index(text)
    body = b""
    body += chunk(0x0100, struct.pack("<II", 1, 0xFFFFFFFF), struct.pack("<II", index("android"), index(ANDROID_NS)))

    def element(node):
        nonlocal body
        tag, attributes, children = node
        encoded = []
        for name, value in sorted(attributes, key=lambda a: ATTR.get(a[0], 0xFFFFFFFF)):
            ns = index(ANDROID_NS) if name in ATTR else 0xFFFFFFFF
            name_index = index(name)
            if isinstance(value, bool):
                raw, kind, data = 0xFFFFFFFF, TYPE_BOOL, 0xFFFFFFFF if value else 0
            elif isinstance(value, int):
                raw, kind, data = 0xFFFFFFFF, TYPE_INT, value
            else:
                raw = index(value)
                kind, data = TYPE_STRING, raw
            encoded.append(struct.pack("<IIIHBBI", ns, name_index, raw, 8, 0, kind, data))
        extension = struct.pack("<IIHHHHHH", 0xFFFFFFFF, index(tag), 20, 20, len(encoded), 0, 0, 0)
        body += chunk(0x0102, struct.pack("<II", 1, 0xFFFFFFFF), extension + b"".join(encoded))
        for child in children:
            element(child)
        body += chunk(0x0103, struct.pack("<II", 1, 0xFFFFFFFF), struct.pack("<II", 0xFFFFFFFF, index(tag)))

    element(root)
    body += chunk(0x0101, struct.pack("<II", 1, 0xFFFFFFFF), struct.pack("<II", index("android"), index(ANDROID_NS)))

    resource_map = chunk(0x0180, b"", b"".join(struct.pack("<I", ATTR[n]) for n in attr_names))
    return chunk(0x0003, b"", string_pool(strings) + resource_map + body)


def walk_attr_names(node):
    tag, attributes, children = node
    for name, _ in attributes:
        yield name
    for child in children:
        yield from walk_attr_names(child)


def chunk(kind, header_extra, payload):
    header_size = 8 + len(header_extra)
    return struct.pack("<HHI", kind, header_size, header_size + len(payload)) + header_extra + payload


def string_pool(strings):
    data = b""
    offsets = []
    for text in strings:
        offsets.append(len(data))
        units = text.encode("utf-16-le")
        data += struct.pack("<H", len(units) // 2) + units + b"\x00\x00"
    while len(data) % 4:
        data += b"\x00"
    strings_start = 28 + 4 * len(strings)
    extra = struct.pack("<IIIII", len(strings), 0, 0, strings_start, 0)
    return chunk(0x0001, extra, b"".join(struct.pack("<I", o) for o in offsets) + data)


def b64sha256(data):
    return base64.b64encode(hashlib.sha256(data).digest()).decode()


def sign(files, work):
    header = "Manifest-Version: 1.0\r\nCreated-By: tether make-test-apk\r\n\r\n"
    sections = {name: f"Name: {name}\r\nSHA-256-Digest: {b64sha256(data)}\r\n\r\n" for name, data in files}
    manifest = (header + "".join(sections.values())).encode()
    sf = "Signature-Version: 1.0\r\nCreated-By: tether make-test-apk\r\n"
    sf += f"SHA-256-Digest-Manifest: {b64sha256(manifest)}\r\n\r\n"
    for name, section in sections.items():
        sf += f"Name: {name}\r\nSHA-256-Digest: {b64sha256(section.encode())}\r\n\r\n"
    key, cert, sf_path, sig = (os.path.join(work, n) for n in ("key.pem", "cert.pem", "CERT.SF", "CERT.RSA"))
    with open(sf_path, "wb") as f:
        f.write(sf.encode())
    subprocess.run(
        ["openssl", "req", "-x509", "-newkey", "rsa:2048", "-nodes", "-keyout", key, "-out", cert,
         "-days", "10000", "-subj", "/CN=Tether Test", "-sha256"],
        check=True, capture_output=True)
    subprocess.run(
        ["openssl", "smime", "-sign", "-binary", "-noattr", "-md", "sha256", "-in", sf_path,
         "-signer", cert, "-inkey", key, "-outform", "DER", "-out", sig],
        check=True, capture_output=True)
    with open(sig, "rb") as f:
        return manifest, sf.encode(), f.read()


def main():
    fleet = "--fleet" in sys.argv[1:]
    if fleet and (len(sys.argv) != 3 or sys.argv[1] != "--fleet"):
        sys.exit("Use --fleet NEW_FILE.apk for the disposable worker fixture")
    debuggable = fleet or "--debuggable" in sys.argv[1:]
    here = os.path.dirname(os.path.abspath(__file__))
    name = "TetherDebugApp.apk" if debuggable else "TetherTestApp.apk"
    out = os.path.join(here, "..", "Tests", "TetherAndroidTests", "Fixtures", name)
    package = DEBUG_PACKAGE if debuggable else PACKAGE
    tree = manifest(package, debuggable)
    if fleet:
        # Request a runtime permission without adding executable code.
        # Sign once for both jobs, keeping the checked-in fixtures unchanged.
        out = sys.argv[2]
        tree[2].insert(1, ("uses-permission", [("name", "android.permission.CAMERA")], []))
    files = [("AndroidManifest.xml", binary_xml(tree))]
    with tempfile.TemporaryDirectory() as work:
        manifest_file, sf, sig = sign(files, work)
    with zipfile.ZipFile(out, "x" if fleet else "w", zipfile.ZIP_DEFLATED) as apk:
        for entry, data in files:
            apk.writestr(entry, data)
        apk.writestr("META-INF/MANIFEST.MF", manifest_file)
        apk.writestr("META-INF/CERT.SF", sf)
        apk.writestr("META-INF/CERT.RSA", sig)
    print(os.path.normpath(out), os.path.getsize(out), "bytes")


if __name__ == "__main__":
    sys.exit(main())
