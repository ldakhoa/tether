"""Package the Codex plugin. Use --bundled for the standalone skills-only variant."""

import argparse
from base64 import b64encode
import hashlib
import json
import os
from pathlib import Path
import re
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile, ZipInfo

HERE = Path(__file__).resolve().parent
ROOT = HERE.parents[1]
PLUGIN = HERE / "codex-plugin"
BUNDLE = HERE / "codex-bundle"
PREVIEW = ROOT / "build" / "tether-preview"
OUTPUT = ROOT / "build" / "tether-preview-codex.zip"
BUNDLED_OUTPUT = OUTPUT.with_name("tether-preview-codex-bundled.zip")
SKILL = "skills/preview"
MANIFEST = ".codex-plugin/plugin.json"
COMMON = ("assets/icon.png", f"{SKILL}/agents/openai.yaml")
FILES = (
    MANIFEST, ".mcp.json", *COMMON, f"{SKILL}/SKILL.md", f"{SKILL}/references/hosted.md",
    f"{SKILL}/references/built-in-compiler.md", f"{SKILL}/references/layout.md", f"{SKILL}/scripts/prepare.py",
    f"{SKILL}/scripts/measure.py", f"{SKILL}/scripts/profiles.json",
)


def read(root, name):
    path = root / name
    if path.is_symlink() or not path.is_file() or not path.resolve().is_relative_to(root):
        raise ValueError(f"Missing or unsafe plugin file: {name}")
    return path.read_bytes()


def write_archive(files, output):
    output.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        archive = Path(work) / output.name
        with ZipFile(archive, "x") as plugin:
            # Stable order and timestamps make the uploaded archive reproducible.
            for name, data in sorted(files.items()):
                plugin.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED)
        with ZipFile(archive) as check:
            if check.testzip() is not None:
                raise ValueError("Damaged Codex plugin archive.")
        os.replace(archive, output)


def package(output=OUTPUT):
    """Export the same skill and layout tools as the source marketplace."""
    files = {name: read(PLUGIN, name) for name in FILES}
    files["LICENSE"] = read(ROOT, "LICENSE")
    info = json.loads(files[MANIFEST])
    if info.get("mcpServers") != "./.mcp.json" or info.get("skills") != "./skills/":
        raise ValueError("Missing layout tools or preview skill.")
    config = json.loads(files[".mcp.json"])
    server = {"url": "https://tethercli.space/mcp", "extensions": {"com.openai": {"auth": {"type": "none"}}}}
    if config != {"mcpServers": {"tether-layout": server}}:
        raise ValueError("Unexpected layout service configuration.")
    revision = json.loads(files[f"{SKILL}/scripts/profiles.json"])["revision"]
    if (not re.fullmatch("[0-9a-f]{40}", revision)
            or f'REVISION = "{revision}"'.encode() not in files[f"{SKILL}/scripts/prepare.py"]
            or revision.encode() not in files[f"{SKILL}/SKILL.md"]):
        raise ValueError("The preview source and display profiles must use the same revision.")
    write_archive(files, output)


def runtime_files(preview):
    """Only the preview's public resources and server code belong in a plugin."""
    scripts = {"__main__.py": "preview.py", "render.py": "render.py", "agent.py": "agent.py",
               "follow.py": "follow.py", "accessibility.js": "accessibility.js"}
    with ZipFile(preview) as program:
        for name, path in scripts.items():
            if program.read(name) != (HERE / path).read_bytes():
                raise ValueError(f"Run make web-preview again to update {path}.")
        if program.read("LICENSE.txt") != (ROOT / "LICENSE").read_bytes():
            raise ValueError("Tether license mismatch.")
        page = program.read("preview.html").decode("utf-8")
        links = re.findall(r'(?:src|href)="\./(assets/[^"]+)"', page)
        if not any(link.endswith(".js") for link in links) or set(links) - set(program.namelist()):
            raise ValueError("Missing browser assets. Run make web-preview again.")
        for name in program.namelist():
            if name == "lakeside.html":
                continue  # The skill always launches the user's SwiftUI build.
            if (name not in scripts and name not in {"LICENSE.txt", "THIRD-PARTY-LICENSES.txt", "preview.html", "portal.html"}
                    and not re.fullmatch(r"assets/[\w.@-]+\.(?:js|css|png|svg|bin)", name)):
                raise ValueError(f"Unexpected file in Tether Preview: {name}")
            yield name, program.read(name)


def package_bundled(preview=PREVIEW, output=BUNDLED_OUTPUT):
    """Keep the self-contained skill available for workspaces without outbound access."""
    files = {name: read(PLUGIN, name) for name in COMMON}
    files[MANIFEST] = read(BUNDLE, "plugin.json")
    files[f"{SKILL}/SKILL.md"] = read(BUNDLE, "preview.md")
    files[f"{SKILL}/references/hosted.md"] = read(BUNDLE, "references/hosted.md")
    manifest = {}
    for name, data in runtime_files(preview):
        if name in manifest:
            raise ValueError(f"Duplicate file in Tether Preview: {name}")
        manifest[name] = hashlib.sha256(data).hexdigest()
        if name.endswith((".bin", ".png")):
            name += ".b64.txt"
            data = b64encode(data)
        else:
            data.decode("utf-8")  # Hosted providers read the skill as text.
        files[f"{SKILL}/assets/live/{name}"] = data
    if not {"preview.html", "portal.html", "THIRD-PARTY-LICENSES.txt"} <= manifest.keys() or not any(
            name.startswith("assets/duo-") and name.endswith(".bin") for name in manifest):
        raise ValueError("The preview is missing the browser page, licenses or Duo model.")
    index = (json.dumps(manifest, sort_keys=True, indent=2) + "\n").encode()
    files[f"{SKILL}/assets/runtime.json"] = index
    source = read(BUNDLE, "scripts/prepare.py").decode()
    if source.count("BUNDLE_SHA256 = None") != 1:
        raise ValueError("Can't pin the runtime manifest in the setup helper.")
    pin = hashlib.sha256(index).hexdigest()
    files[f"{SKILL}/scripts/prepare.py"] = source.replace(
        "BUNDLE_SHA256 = None", f'BUNDLE_SHA256 = "{pin}"').encode()
    write_archive(files, output)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundled", action="store_true", help="Include the browser runtime and omit remote tools")
    if parser.parse_args().bundled:
        package_bundled()
        print(BUNDLED_OUTPUT.relative_to(ROOT))
    else:
        package()
        print(OUTPUT.relative_to(ROOT))
