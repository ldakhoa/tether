"""Pack the Vite preview and a Python standard-library server into one executable."""

import base64
from pathlib import Path
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

here = Path(__file__).resolve().parent
root = here.parents[1]
site = root / "build" / "web-preview"
target = site.parent / "tether-preview"
photo = root / "Tools" / "LakesideDemo" / "Assets" / "cabin.webp"
demo = (here / "lakeside.html").read_bytes().replace(b"{{cabin}}", base64.b64encode(photo.read_bytes()))

with tempfile.TemporaryDirectory(dir=site.parent) as directory:
    path = Path(directory) / target.name
    path.write_bytes(b"#!/usr/bin/env python3\n")
    with ZipFile(path, "a", compression=ZIP_DEFLATED) as bundle:
        bundle.write(here / "preview.py", "__main__.py")
        bundle.write(here / "render.py", "render.py")
        bundle.write(here / "agent.py", "agent.py")
        bundle.write(here / "follow.py", "follow.py")
        bundle.write(here / "accessibility.js", "accessibility.js")
        bundle.write(root / "LICENSE", "LICENSE.txt")
        bundle.writestr("lakeside.html", demo)
        for file in (site / "preview.html", site / "THIRD-PARTY-LICENSES.txt", *sorted((site / "assets").iterdir())):
            if not file.is_file() or file.is_symlink() or file.suffix not in (".css", ".html", ".js", ".png", ".svg", ".txt", ".bin"):
                raise ValueError(f"Unexpected file in the preview build: {file.name}")
            bundle.write(file, file.relative_to(site))
    path.chmod(0o755)
    path.replace(target)

print(f"{target.relative_to(root)} ({target.stat().st_size:,} bytes)")
