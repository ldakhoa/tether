"""Take a picture of an app's first screen and of each of its previews, in the looks that are asked for.

With an earlier version of the app beside it, only the pictures that are not the same in both are
kept. still.js sees to it that the same code gives the same picture.

The folder has the pictures, `pictures.json`, which says what they show, and a page to look at them.
comment.py shows them on a pull request.
"""

import asyncio
import base64
from http.server import ThreadingHTTPServer
import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
import sys
import threading

import build
from hot.engine import CompileError, Engine
from hot.runtime import Runtime
from pictures.comment import LOOKS, page

HERE = Path(__file__).resolve().parent
# Upright, in points.
SIZES = {"iphone": (402, 874), "ipad": (820, 1180), "iphone-duo": (466, 678)}
DENSITY = 2
# How long the app runs before its picture is taken, in its own time.
PASSES_MS = 1000
LIMIT_SECONDS = 90
# No preview has this name, so nothing of the app runs while its previews are listed.
NONE = "-"

SHOW = """async ([parts, id, look, time]) => {
  document.getElementById('controls').style.display = 'none';
  try {
    window.tetherShow({ id });
    window.tetherLook(look);
    await window.tetherHot(parts);
    await window.tetherPass(time);
  } catch (error) { console.error(error); }
  // It is there again once an app has stopped.
  return document.getElementById('status')?.textContent ?? '';
}"""

# How many pixels differ by more than a trace.
DIFFERENT = """async pictures => {
  const [one, other] = await Promise.all(pictures.map(async code => {
    const image = await createImageBitmap(new Blob([Uint8Array.from(atob(code), byte => byte.charCodeAt(0))]));
    const context = new OffscreenCanvas(image.width, image.height).getContext('2d');
    context.drawImage(image, 0, 0);
    return context.getImageData(0, 0, image.width, image.height);
  }));
  if (one.width !== other.width || one.height !== other.height) return Infinity;
  let count = 0;
  for (let at = 0; at < one.data.length; at += 4) {
    if ([0, 1, 2].some(part => Math.abs(one.data[at + part] - other.data[at + part]) > 4)) count++;
  }
  return count;
}"""


def look_of(name):
    """A look by its name or, for a language, by the language's code."""
    if name not in LOOKS and not re.fullmatch(r"[a-z]{2,3}(-[A-Za-z0-9]{2,8})*", name):
        raise ValueError(f"{name} is not a look. Choose {', '.join(LOOKS)} or a language such as fr.")
    return name


class Version:
    """One version of the app: what a page needs to run it, or why there is none."""

    def __init__(self, source, name):
        self.name, self.page, self.parts, self.error = name, None, [], ""
        try:
            engine = Engine(source, name)
            self.page, _ = engine.start()
            self.parts = [dict(kind=part.kind, code=base64.b64encode(part.data).decode(), forget=part.forget)
                          for part in engine.parts()]
        except subprocess.CalledProcessError as error:
            self.error = f"{Path(error.cmd[0]).name} failed.\n{(error.stderr or b'').decode(errors='replace')[-2000:]}"
        except (CompileError, OSError, ValueError) as error:
            self.error = str(error)


class Camera:
    def __init__(self, browser, port, device, failure):
        """`failure` is the error that the browser's driver raises."""
        self.browser, self.port, self.size, self.failure = browser, port, SIZES[device], failure
        # Each page draws without a graphics card, on all the cores that it gets.
        self.free = asyncio.Semaphore(max(1, os.cpu_count() or 1))

    async def open(self, *what):
        async with self.free:
            return await asyncio.wait_for(self.run(*what), LIMIT_SECONDS)

    async def run(self, side, version, preview, look, time, then):
        """Runs the app, or one of its previews, in a page of its own, so that nothing it keeps reaches
        another picture. Returns what `then` makes of it and, if it stopped, why."""
        address = f"http://127.0.0.1:{self.port}/{side}?device=window"
        width, height = reversed(self.size) if preview.get("isLandscape") else self.size
        context = await self.browser.new_context(
            viewport=dict(width=width, height=height), device_scale_factor=DENSITY, locale="en-US", timezone_id="UTC",
            color_scheme="dark" if look == "dark" else "light", service_workers="block", accept_downloads=False)
        try:
            await context.add_init_script(path=HERE / "still.js")
            # The app has no network here, as its answers would not stay the same.
            await context.route("**/*", lambda route: route.continue_() if route.request.url == address else route.abort())
            tab = await context.new_page()
            await tab.goto(address)
            style = dict(textSize="accessibility-large" if look == "large-text" else "", language="" if look in LOOKS else look)
            stopped = await tab.evaluate(SHOW, [version.parts, preview["id"], style, time])
            return None if stopped else await then(tab), stopped.replace("The app stopped.\n", "", 1)
        finally:
            await context.close()

    async def previews(self, side, version):
        """The app itself and its previews, by their identifiers."""
        if not version.page:
            return {}
        found, stopped = await self.open(side, version, dict(id=NONE), "light", 0,
                                         lambda tab: tab.evaluate("() => window.tetherPreviews()"))
        if stopped:
            raise ValueError(f"The app's previews could not be read. {stopped}")
        return {preview["id"]: preview for preview in [dict(id="", name=version.name, file="", line=0), *json.loads(found)["previews"]]}

    async def picture(self, side, version, preview, look):
        if not preview:
            return None, ""
        try:
            return await self.open(side, version, preview, look, PASSES_MS, lambda tab: tab.screenshot())
        except asyncio.TimeoutError:
            return None, "It took too long to open."
        except self.failure as error:
            # Its page can also be too much for the browser, such as for its memory. The others go on.
            if not self.browser.is_connected():
                raise
            return None, str(error).partition("\n")[0]


async def compare(versions, device, looks, folder):
    """Writes the pictures, and returns what `pictures.json` lists and how many there were to compare."""
    from playwright.async_api import Error, async_playwright
    with ThreadingHTTPServer(("127.0.0.1", 0), build.Handler) as server:
        server.daemon_threads = True
        server.files = {f"/{side}": (version.page, "text/html") for side, version in versions.items() if version.page}
        threading.Thread(target=server.serve_forever, daemon=True).start()
        async with async_playwright() as playwright:
            installed = shutil.which("chromium") or shutil.which("google-chrome")
            where = (dict(executable_path=installed) if installed else dict(channel="chrome") if sys.platform == "darwin" else {})
            browser = await playwright.chromium.launch(args=["--enable-unsafe-swiftshader"], **where)
            try:
                camera = Camera(browser, server.server_port, device, Error)
                previews = {side: await camera.previews(side, version) for side, version in versions.items()}
                # In the order of the new version, and then what it no longer has.
                every = list(dict.fromkeys(id for side in ("after", "before") for id in previews.get(side, {})))
                judge = await browser.new_page()

                async def one(id, look):
                    sides = {side: previews[side].get(id) for side in versions}
                    shots = dict(zip(sides, await asyncio.gather(*(
                        camera.picture(side, versions[side], preview, look) for side, preview in sides.items()))))
                    if "before" in versions and all(sides.values()):
                        pictures = [picture for picture, _ in shots.values()]
                        if shots["before"] == shots["after"] or all(pictures) and not await judge.evaluate(
                                DIFFERENT, [base64.b64encode(picture).decode() for picture in pictures]):
                            return None
                    shown = sides["after"] or sides["before"]
                    return dict(title=shown.get("name") or shown["file"].removesuffix(".swift"), file=shown["file"], line=shown["line"],
                                look=look), {side: (preview, *shots[side]) for side, preview in sides.items()}

                found = await asyncio.gather(*(one(id, look) for id in every for look in looks))
            finally:
                await browser.close()
        server.shutdown()
    changes = []
    for item, sides in filter(None, found):
        for side, (preview, picture, stopped) in sides.items():
            if picture:
                item[side] = f"{len(changes) + 1:02}-{side}.png"
                (folder / item[side]).write_bytes(picture)
            elif preview:
                item[side + "Stopped"] = stopped
        changes.append(item)
    return changes, len(found)


def take(source, folder, before=None, name=None, device="iphone", looks=("light",)):
    if not importlib.util.find_spec("playwright"):
        raise ValueError("Taking pictures needs Playwright and Chromium or Chrome. Run: python3 -m pip install playwright")
    if folder.exists() and any(folder.iterdir()):
        raise ValueError(f"{folder} is not empty. Choose a new folder.")
    folder.mkdir(parents=True, exist_ok=True)
    name = name or source.resolve().stem
    looks = list(dict.fromkeys(map(look_of, looks)))
    # Whatever fails from here on is about the app.
    build.check_tools()
    Runtime()
    versions = dict(before=Version(before, name)) if before else {}
    versions["after"] = Version(source, name)
    result = dict(name=name, device=device, compared=bool(before), count=0, changes=[],
                  errors={side: version.error for side, version in versions.items() if version.error})
    if not versions["after"].error:
        result["changes"], result["count"] = asyncio.run(compare(versions, device, looks, folder))
    (folder / "pictures.json").write_text(json.dumps(result, indent=1) + "\n")
    (folder / "index.html").write_text(page(result))
    return result
