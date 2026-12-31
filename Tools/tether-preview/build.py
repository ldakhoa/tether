"""Pack the Vite preview and a Python standard-library server into one executable."""

import base64
from pathlib import Path
import re
import tempfile
from zipfile import ZIP_DEFLATED, ZipFile

here = Path(__file__).resolve().parent
root = here.parents[1]
site = root / "build" / "web-preview"
portal = site.with_name("web-preview-portal")
target = site.parent / "tether-preview"
photo = root / "Tools" / "LakesideDemo" / "Assets" / "cabin.webp"
demo = (here / "lakeside.html").read_bytes().replace(b"{{cabin}}", base64.b64encode(photo.read_bytes()))


def portal_page():
    """Keep the owner's initial viewer load independent of parallel module requests."""
    page = (portal / "preview.html").read_text()
    page = re.sub(r'<link rel="icon"[^>]*>', '<link rel="icon" href="data:,">', page)
    for tag, pattern in (
        ('script type="module"', r'<script type="module" crossorigin src="/(assets/[\w.-]+\.js)"></script>'),
        ('style', r'<link rel="stylesheet" crossorigin href="/(assets/[\w.-]+\.css)">'),
    ):
        entry = re.search(pattern, page)
        if not entry or len(re.findall(pattern, page)) != 1:
            raise ValueError(f"Expected one portal {tag} entry")
        content = (portal / entry[1]).read_text()
        end = "</" + tag.split()[0]
        if end in content.lower():
            raise ValueError(f"Unexpected closing tag in portal {tag}")
        page = page.replace(entry[0], f"<{tag}>{content}{end}>")
    return page


with tempfile.TemporaryDirectory(dir=site.parent) as directory:
    path = Path(directory) / target.name
    path.write_bytes(b"#!/usr/bin/env python3\n")
    with ZipFile(path, "a", compression=ZIP_DEFLATED) as bundle:
        bundle.writestr("portal.html", portal_page())
        # The portal uses the same workers, icons and device models as the static export.
        for asset in (portal / "assets").iterdir():
            if asset.name.startswith(("index-", "style-")):
                continue
            if asset.read_bytes() != (site / "assets" / asset.name).read_bytes():
                raise ValueError(f"Different portal resource: {asset.name}")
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
