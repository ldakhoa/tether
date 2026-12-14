#!/usr/bin/env python3
"""Turns screenshots of Lakeside into the pictures and layouts the demo's devices show.

    App/Scripts/import-demo-screens.py <shots folder> [out folder, default App/DemoScreens]

The shots folder holds, for each kind of device, a PNG of Lakeside's listing screen taken on a
simulator or emulator made for it, and beside it the screen's accessibility elements as JSON:

    <device>-<appearance>-listing.png        e.g. iphone-dark-listing.png
    <device>-<appearance>-listing.json
    <device>-<appearance>-listing-landscape.png   (optional, the device held sideways;
                                                   <device>-landscape-<appearance>-listing.png too)

The JSON is either what Tether's `describe_ui` returned (`nodes` with a `rect` each, and the
`viewport`) or a list of `elements` with a `frame` each, both in points with `index` and
`parentIndex`. An Android view's class and resource ID become the role and identifier Tether
reports for them, and the status bar's own elements (marked `systemBar`) are left out.

<device> is one of iphone, ipad, duo-cover, duo-inner, pixel, watch, and <appearance> light or
dark. The watch has a dark shot only, as watchOS has one appearance; its PNG and JSON are the
`en-top` screenshot and the `en-top-elements` file that Lakeside's watch UI tests keep
(`Tools/LakesideDemo/WatchUITests`). For each device found this writes:

    lakeside-<device>[-landscape]-<appearance>.heic   two pixels to a point, compressed
    lakeside-<device>.json                            size in points, scale, elements

The elements are the screen's top-level accessibility elements (the children of the app's node,
or of an unlabelled container such as a scroll view),
read from the light shot's JSON, or the dark one's when there is no light one. Those that reach
beyond the screen (the rest of a list that scrolls) are left out, since the picture does not show
them whole. Lakeside's title is marked as a heading, as its README describes it. Needs macOS's
`sips`.
"""

import json
import subprocess
import sys
from pathlib import Path

DEVICES = ["iphone", "ipad", "duo-cover", "duo-inner", "pixel", "watch"]
APPEARANCES = ["light", "dark"]
# Pixels per point in the bundled pictures: enough for the mirror at any size the window gives
# it, at about a ninth of a 3x screenshot's pixels.
PICTURE_SCALE = 2
HEIC_QUALITY = 55
HEADINGS = {"listing_title"}
# The pixels per point screens have. A screenshot's width over its rounded width in points lands
# beside one of them (1080 / 393 is 2.748 on a screen of 2.75).
SCALES = [1, 1.5, 2, 2.625, 2.75, 3, 3.5, 4]
# Tether's role for an Android view class (`AndroidAccessibility.role(forClass:)`), for the classes
# Lakeside uses; any other is a group.
ANDROID_ROLES = {
    "Button": "Button", "ImageButton": "Button", "TextView": "StaticText", "ImageView": "Image",
    "EditText": "TextField", "ScrollView": "ScrollArea", "WebView": "WebArea",
}


def describe(path):
    """The screen's nodes, each with `type`, `rect` and its `parentIndex`, and its size in points."""
    data = json.loads(path.read_text())
    data = data.get("data", data)
    if "nodes" in data:
        root = next(node for node in data["nodes"] if node.get("parentIndex") is None)
        size = data.get("viewport") or root["rect"]
        return data["nodes"], (size["width"], size["height"])
    nodes = []
    for element in data["elements"]:
        if element.get("systemBar"):
            continue
        node = dict(element, rect=element["frame"])
        if "." in node["type"]:
            node["type"] = ANDROID_ROLES.get(node["type"].rsplit(".", 1)[-1], "Group")
            # The window's own containers have IDs of the system's; they stand for their children.
            if node.get("identifier", "").startswith("android:id/"):
                del node["identifier"]
        if element.get("heading"):
            node["traits"] = ["header"]
        # XCTest names a navigation bar by its title, as an identifier; that is its label too.
        if node["type"] == "NavigationBar" and not node.get("label") and node.get("identifier"):
            node["label"] = node["identifier"]
        nodes.append(node)
    return nodes, tuple(data["points"])


def layout(described, png_size):
    nodes, (width, height) = described
    indices = {node["index"] for node in nodes}
    children = {}
    for node in nodes:
        parent = node.get("parentIndex")
        children.setdefault(parent if parent in indices else None, []).append(node)

    def top_level(parent):
        # A container without an identifier (a scroll view holding the details, which may borrow
        # a label from what it holds) stands for its children, and a picture with neither a label
        # nor an identifier (an icon beside a text) is left out.
        for node in children.get(parent, []):
            if not node.get("identifier") and children.get(node["index"]):
                yield from top_level(node["index"])
            elif node.get("label") or node.get("identifier"):
                yield node

    roots = children.get(None, [])
    # An app's node holds the screen's elements; a screen without one (Android's) starts with them.
    start = roots[0]["index"] if len(roots) == 1 and roots[0]["type"] == "Application" else None
    elements = []
    for node in top_level(start):
        rect = node["rect"]
        # Half a point of slack, for sizes the shot's JSON gives rounded.
        left, top = rect["x"], rect["y"]
        if min(left, top) < -0.5 or left + rect["width"] > width + 0.5 or top + rect["height"] > height + 0.5:
            continue
        element = {"role": node["type"]}
        for key in ("label", "value", "identifier"):
            if node.get(key):
                element[key] = node[key]
        element["frame"] = [number(rect[k]) for k in ("x", "y", "width", "height")]
        traits = list(node.get("traits") or [])
        if (node.get("identifier") or "").rsplit("/", 1)[-1] in HEADINGS and "header" not in traits:
            traits.append("header")
        if traits:
            element["traits"] = traits
        elements.append(element)
    # The screen's own pixels per point, as the device has it (2.625 or 2.75 on a Pixel), and its
    # size in points from that, which the shot's JSON may give rounded.
    scale = round(png_size[0] / width, 3)
    nearest = min(SCALES, key=lambda known: abs(known - scale))
    if abs(nearest - scale) < 0.01:
        scale = nearest
        width, height = png_size[0] / scale, png_size[1] / scale
    return {"size": [number(width), number(height)], "scale": number(scale), "elements": elements}


def number(value):
    """Two decimals, and a whole number without any."""
    rounded = round(value, 2)
    return int(rounded) if rounded == int(rounded) else rounded


def dumps(result):
    """The layout with one element to a line, so a change shows as one line in a diff."""
    compact = lambda value: json.dumps(value, ensure_ascii=False, separators=(", ", ": "))
    elements = ",\n".join(f"  {compact(element)}" for element in result["elements"])
    return (
        f'{{\n "size": {compact(result["size"])},\n "scale": {compact(result["scale"])},\n'
        f' "elements": [\n{elements}\n ]\n}}\n'
    )


def pixel_size(png):
    output = subprocess.run(
        ["sips", "-g", "pixelWidth", "-g", "pixelHeight", str(png)], capture_output=True, text=True, check=True)
    values = dict(line.split(": ") for line in output.stdout.strip().splitlines()[1:])
    return int(values["  pixelWidth"]), int(values["  pixelHeight"])


def picture(png, heic, points_wide):
    width = round(points_wide * PICTURE_SCALE)
    subprocess.run(
        ["sips", "-s", "format", "heic", "-s", "formatOptions", str(HEIC_QUALITY), "--resampleWidth", str(width),
         str(png), "--out", str(heic)],
        capture_output=True, check=True)


def main():
    if len(sys.argv) < 2:
        sys.exit(__doc__)
    shots = Path(sys.argv[1])
    out = Path(sys.argv[2]) if len(sys.argv) > 2 else Path(__file__).resolve().parent.parent / "DemoScreens"
    out.mkdir(parents=True, exist_ok=True)
    for device in DEVICES:
        found = [a for a in APPEARANCES if (shots / f"{device}-{a}-listing.png").exists()]
        if not found:
            print(f"{device}: no shots", file=sys.stderr)
            continue
        source = next((shots / f"{device}-{a}-listing.json" for a in found if (shots / f"{device}-{a}-listing.json").exists()), None)
        if source is None:
            print(f"{device}: no describe_ui JSON", file=sys.stderr)
            continue
        described = describe(source)
        result = layout(described, pixel_size(shots / f"{device}-{found[0]}-listing.png"))
        (out / f"lakeside-{device}.json").write_text(dumps(result))
        width = result["size"][0]
        for appearance in found:
            picture(shots / f"{device}-{appearance}-listing.png", out / f"lakeside-{device}-{appearance}.heic", width)
        for appearance in APPEARANCES:
            names = [f"{device}-{appearance}-listing-landscape.png", f"{device}-landscape-{appearance}-listing.png"]
            landscape = next((shots / name for name in names if (shots / name).exists()), None)
            if landscape:
                picture(landscape, out / f"lakeside-{device}-landscape-{appearance}.heic", result["size"][1])
        print(f"{device}: {', '.join(found)}, {len(result['elements'])} elements")


if __name__ == "__main__":
    main()
