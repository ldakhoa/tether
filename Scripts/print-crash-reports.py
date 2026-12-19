#!/usr/bin/env python3
"""Print the crashed thread of each crash report macOS wrote for this user, for a CI log.

A test process that traps leaves only a signal number in the output of `swift test`.
"""

import json
import pathlib
import sys


def summary(path):
    header, _, body = path.read_text(errors="replace").partition("\n")
    report = json.loads(body)
    lines = [f"{json.loads(header).get('app_name', path.name)}: {report.get('exception', {}).get('type')}"]
    for messages in report.get("asi", {}).values():
        lines += [f"  {message}" for message in messages]
    images = report.get("usedImages", [])
    thread = next((t for t in report.get("threads", []) if t.get("triggered")), {})
    lines.append(f"  queue: {thread.get('queue', thread.get('name', 'none'))}")
    for frame in thread.get("frames", [])[:30]:
        image = images[frame["imageIndex"]].get("name", "?") if "imageIndex" in frame else "?"
        place = f" {frame['sourceFile']}:{frame.get('sourceLine')}" if "sourceFile" in frame else ""
        lines.append(f"  {image}: {frame.get('symbol', hex(frame.get('imageOffset', 0)))}{place}")
    return "\n".join(lines)


def main():
    folder = pathlib.Path(sys.argv[1]) if len(sys.argv) > 1 else pathlib.Path.home() / "Library/Logs/DiagnosticReports"
    reports = sorted(folder.glob("*.ips"), key=lambda path: path.stat().st_mtime)
    for path in reports[-5:]:
        try:
            print(summary(path))
        except (ValueError, KeyError, IndexError) as error:
            print(f"{path.name}: could not be read ({error})")
    if not reports:
        print("No crash reports.")


if __name__ == "__main__":
    main()
