"""Prepare a skills-only directory upload. Does not install, publish or submit it.

Run make web-preview first. The archive contains the reviewed browser and
Python files individually, so the installed skill works without a git checkout.
"""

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
PREVIEW = ROOT / "build" / "tether-preview"
OUTPUT = ROOT / "build" / "tether-preview-codex.zip"
SKILL = "skills/preview"
FILES = (
    ".codex-plugin/plugin.json", "assets/icon.png", f"{SKILL}/SKILL.md",
    f"{SKILL}/agents/openai.yaml", f"{SKILL}/references/hosted.md",
)


def runtime_files(preview):
    """Only the preview's public resources and server code belong in a plugin."""
    scripts = {"__main__.py": "preview.py", "render.py": "render.py", "agent.py": "agent.py",
               "accessibility.js": "accessibility.js"}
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
            if (name not in scripts and name not in {"LICENSE.txt", "THIRD-PARTY-LICENSES.txt", "preview.html"}
                    and not re.fullmatch(r"assets/[\w.@-]+\.(?:js|css|png|svg|bin)", name)):
                raise ValueError(f"Unexpected file in Tether Preview: {name}")
            yield name, program.read(name)


def package(preview=PREVIEW, output=OUTPUT):
    manifest = {}
    with tempfile.TemporaryDirectory(dir=output.parent) as work:
        archive = Path(work) / output.name
        with ZipFile(archive, "x") as plugin:
            def write(name, data):
                # Use a fixed timestamp so rebuilding the same inputs preserves the upload digest.
                plugin.writestr(ZipInfo(name), data, compress_type=ZIP_DEFLATED)

            for name in FILES:
                path = PLUGIN / name
                if path.is_symlink() or not path.is_file():
                    raise ValueError(f"Missing plugin file: {name}")
                write(name, path.read_bytes())
            for name, data in runtime_files(preview):
                if name in manifest:
                    raise ValueError(f"Duplicate file in Tether Preview: {name}")
                manifest[name] = hashlib.sha256(data).hexdigest()
                if name.endswith((".bin", ".png")):
                    name += ".b64.txt"
                    data = b64encode(data)
                else:
                    data.decode("utf-8")  # Hosted providers read the skill as text.
                write(f"{SKILL}/assets/live/{name}", data)
            if not {"preview.html", "THIRD-PARTY-LICENSES.txt"} <= manifest.keys() or not any(
                    name.startswith("assets/duo-") and name.endswith(".bin") for name in manifest):
                raise ValueError("The preview is missing the browser page, licenses or Duo model.")
            index = (json.dumps(manifest, sort_keys=True, indent=2) + "\n").encode()
            write(f"{SKILL}/assets/runtime.json", index)
            helper = f"{SKILL}/scripts/prepare.py"
            source = (PLUGIN / helper).read_text()
            if source.count("BUNDLE_SHA256 = None") != 1:
                raise ValueError("Can't pin the runtime manifest in the setup helper.")
            pin = hashlib.sha256(index).hexdigest()
            write(helper, source.replace("BUNDLE_SHA256 = None", f'BUNDLE_SHA256 = "{pin}"'))
        with ZipFile(archive) as check:
            if check.testzip() is not None:
                raise ValueError("Damaged Codex plugin archive.")
        os.replace(archive, output)


if __name__ == "__main__":
    package()
    print(OUTPUT.relative_to(ROOT))
