"""Synchronize native manifests from Versions.json without resolving dependencies."""

import argparse
import json
from pathlib import Path
import re

SOURCE = "Versions.json"
SEMVER = r"(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)\.(?:0|[1-9][0-9]*)"


def read(root):
    data = json.loads((root / SOURCE).read_text())
    if (set(data) != {"stable", "stableBuild", "nightly"}
            or type(data["stableBuild"]) is not int or data["stableBuild"] < 1):
        raise ValueError("Expected stable, nightly and a positive stableBuild")
    versions = [data[key] for key in ("stable", "nightly")]
    if not all(re.fullmatch(SEMVER, value) for value in versions):
        raise ValueError("Use major.minor.patch without leading zeros")
    stable, nightly = [tuple(map(int, value.split("."))) for value in versions]
    if stable >= nightly:
        raise ValueError("Nightly must be newer than Stable")
    return data


def promoted(data):
    major, minor, _ = map(int, data["nightly"].split("."))
    return {"stable": data["nightly"], "stableBuild": data["stableBuild"] + 1,
            "nightly": f"{major}.{minor + 1}.0"}


def render(root, data, plugin=False):
    stable = data["stable"]
    files = {SOURCE: json.dumps(data, indent=2) + "\n"}

    def replace(path, prefix, values, pattern=SEMVER):
        if path not in files:
            files[path] = (root / path).read_text()
        regex = re.compile(rf"""({prefix}){pattern}(?=["'])""", re.MULTILINE)
        if len(regex.findall(files[path])) != len(values):
            raise ValueError(f"Unexpected version fields in {path}")
        replacements = iter(values)
        files[path] = regex.sub(lambda m: m[1] + next(replacements), files[path])

    if plugin:
        # Run only after the owner has approved the staged npm package.
        path = "Core/crates/tether-cli/skill/.claude-plugin/plugin.json"
        replace(path, '"version": "', [stable])
        replace(path, '"@tether-cli/tether@', [stable])
        return {path: files[path]}

    replace("Project.swift", '"MARKETING_VERSION": "', [stable, data["nightly"]])
    replace("Project.swift", '"CURRENT_PROJECT_VERSION": "', [str(data["stableBuild"]), "1"], r"\d+")
    replace("iOS/Project.swift", '^let version = "', [stable])
    replace("Fleet/Client/fleet.ts", "export const CLIENT = 'fleet-node/", [stable])
    replace("Tools/tether-preview/claude-plugin/.claude-plugin/plugin.json", '"version": "', [stable])
    replace("server.json", '"version": "', [stable, stable])
    replace("Core/Cargo.toml", r'^\[workspace\.package\]\nversion = "', [stable])
    # Cargo records registry and git packages with a source line, even at the same version.
    lock = "Core/Cargo.lock"
    members = re.findall(r'^    "crates/([^"]+)"', files["Core/Cargo.toml"], re.MULTILINE)
    if not members:
        raise ValueError("No workspace members")
    for member in members:
        replace(lock, rf'^name = "{re.escape(member)}"\nversion = "', [stable],
                SEMVER + r'(?="\n(?!source = ))')
    # The Linux window is a workspace of its own that uses some of those crates.
    replace("Linux/Cargo.toml", r'^\[package\]\nname = "tether-window"\n(?:.+\n)*?version = "', [stable])
    lock = "Linux/Cargo.lock"
    for member in ["tether-window", *members]:
        if f'name = "{member}"' in (files.get(lock) or (root / lock).read_text()):
            replace(lock, rf'^name = "{re.escape(member)}"\nversion = "', [stable],
                    SEMVER + r'(?="\n(?!source = ))')
    return files


def sync(root, command):
    data = read(root)
    files = render(root, data)
    drift = [path for path, content in files.items() if (root / path).read_text() != content]
    if command != "sync" and drift:
        raise ValueError(f"Run python3 Scripts/ci/versions.py sync for {', '.join(drift)}")
    if command == "promote":
        files = render(root, promoted(data))
    if command == "plugin":
        files = render(root, data, plugin=True)
    if command != "check":
        for path, content in files.items():
            if (root / path).read_text() != content:
                (root / path).write_text(content)
    return list(files)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("command", choices=["check", "sync", "promote", "plugin"])
    sync(Path.cwd(), parser.parse_args().command)
