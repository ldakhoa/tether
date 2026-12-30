"""The nightly tag advances only after the signed image and its feed are available."""

import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET


OUTPUT = Path("build/nightly")
IMAGE = re.compile(r"Tether-\d+\.\d+\.\d+-nightly\.(\d+)\.dmg")
SPARKLE = "{http://www.andymatuschak.org/xml-namespaces/sparkle}"


def api(path, optional=False):
    result = subprocess.run(["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/{path}"],
                            capture_output=True, text=True)
    if result.returncode:
        if optional and "(HTTP 404)" in result.stderr:
            return None
        raise RuntimeError(result.stderr)
    return json.loads(result.stdout)


def check(sha):
    # main may gain commits during the build. They wait for the next run.
    if api(f"compare/{sha}...main")["status"] not in ("identical", "ahead"):
        raise RuntimeError("Nightly builds only commits that are on main.")
    release = api("releases/tags/nightly", optional=True)
    if release is None:
        if api("git/ref/tags/nightly", optional=True):
            raise RuntimeError("The nightly tag exists without a published prerelease.")
        return {"new": True, "assets": []}
    if not release["prerelease"] or release["draft"] or release.get("immutable"):
        raise RuntimeError("Refusing to change a stable, draft or immutable release.")
    status = api(f"compare/nightly...{sha}")["status"]
    if status == "identical":
        print(f"Nightly already published {sha}. Skipping the Mac build.")
        return None
    if status == "behind":
        # A delayed dispatch or a rerun of an old workflow must never roll Nightly back.
        print(f"Nightly is already newer than {sha}. Skipping.")
        return None
    if status != "ahead":
        raise RuntimeError("main must descend from the last Nightly commit.")
    return release


def images(assets):
    return sorted((int(match[1]), asset["name"]) for asset in assets
                  if (match := IMAGE.fullmatch(asset["name"])))


def plan(sha):
    release = check(sha)
    if release is not None:
        # Start above the local build (1). Count partially uploaded images too.
        number = max([1] + [n for n, _ in images(release["assets"])]) + 1
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"build={number}", file=output)
        print(f"Building Nightly {number} from {sha}.")


def files(build):
    feed = OUTPUT / "appcast.xml"
    item = ET.parse(feed).find("./channel/item")
    version = item.findtext(SPARKLE + "shortVersionString")
    name = f"Tether-{version}-nightly.{build}.dmg"
    if not IMAGE.fullmatch(name) or item.findtext(SPARKLE + "version") != build:
        raise ValueError("Unexpected Nightly version")
    image = OUTPUT / name
    enclosure = item.find("enclosure")
    url = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/releases/download/nightly/{name}"
    if (enclosure.get("url") != url or not enclosure.get(SPARKLE + "edSignature")
            or image.stat().st_size == 0 or enclosure.get("length") != str(image.stat().st_size)):
        raise ValueError("Missing signature or mismatched Nightly image")
    return image, feed


def gh(*args):
    subprocess.run(["gh", *args], check=True)


def publish(sha, build):
    release = check(sha)
    if release is None:
        return
    image, feed = files(build)
    if release.get("new"):
        gh("release", "create", "nightly", image, feed, "--target", sha,
           "--prerelease", "--latest=false", "--title", "Tether Nightly",
           "--notes", "Rolling build from main. The nightly tag identifies the source commit.")
        return

    # Never replace a versioned image, even on a retry after a partial upload.
    assets = release["assets"]
    previous = images(assets)
    if previous and previous[-1][0] >= int(build):
        raise RuntimeError("Build number already uploaded. Run the workflow again from the start.")
    keep = previous[-1][1] if previous else None
    with tempfile.TemporaryDirectory() as backup:
        # --clobber removes the previous asset first. Keep a copy for a failed upload.
        saved = Path(backup) / feed.name
        if any(a["name"] == feed.name for a in assets):
            gh("release", "download", "nightly", "--pattern", feed.name, "--dir", backup)
            # The highest numbered upload might belong to a failed run.
            old = ET.parse(saved).find("./channel/item/enclosure")
            keep = old.attrib["url"].rsplit("/", 1)[-1]
        gh("release", "upload", "nightly", image)
        try:
            gh("release", "upload", "nightly", feed, "--clobber")
        except subprocess.CalledProcessError:
            if saved.exists():
                gh("release", "upload", "nightly", saved, "--clobber")
            raise
    gh("api", "--method", "PATCH", f"repos/{os.environ['GITHUB_REPOSITORY']}/git/refs/tags/nightly",
       "-f", f"sha={sha}", "--silent")
    # Keep the previous image for clients that have just fetched its feed.
    for _, name in previous:
        if name != keep:
            gh("release", "delete-asset", "nightly", name, "--yes")


if __name__ == "__main__":
    if sys.argv[1:] == ["plan"]:
        plan(os.environ["GITHUB_SHA"])
    elif sys.argv[1:] == ["publish"]:
        publish(os.environ["GITHUB_SHA"], os.environ["TETHER_NIGHTLY_BUILD"])
    else:
        sys.exit("usage: nightly.py plan|publish")
