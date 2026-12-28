"""Promote the published Nightly at the dispatch SHA. Only publish writes to GitHub."""

import os
from pathlib import Path
import subprocess
import sys
import xml.etree.ElementTree as ET

import nightly
import versions


def download_feed():
    return subprocess.check_output(["gh", "release", "download", "nightly",
                                    "--pattern", "appcast.xml", "--output", "-"])


def candidate(sha, data):
    api = nightly.api
    if (api("commits/main")["sha"] != sha
            or api("git/ref/tags/nightly")["object"]["sha"] != sha):
        raise ValueError("Wait for a published Nightly at the current head of main")
    release = api("releases/tags/nightly")
    if release["draft"] or not release["prerelease"]:
        raise ValueError("Expected a published Nightly prerelease")
    if api("releases/latest")["tag_name"] != "v" + data["stable"]:
        raise ValueError("Stable version does not match the latest release")
    tag = "v" + data["nightly"]
    if api("git/ref/tags/" + tag, optional=True) or api("releases/tags/" + tag, optional=True):
        raise ValueError(f"{tag} already exists")
    item = ET.fromstring(download_feed()).find("./channel/item")
    build = item.findtext(nightly.SPARKLE + "version")
    name = f"Tether-{data['nightly']}-nightly.{build}.dmg"
    sizes = {a["name"]: a["size"] for a in release["assets"]}
    if not nightly.IMAGE.fullmatch(name) or not sizes.get(name):
        raise ValueError("Published Nightly does not match the planned version")
    validate(item, "nightly", data["nightly"], build, name, sizes[name])
    return name


def validate(item, tag, version, build, name, size):
    url = f"https://github.com/{os.environ['GITHUB_REPOSITORY']}/releases/download/{tag}/{name}"
    enclosure = item.find("enclosure")
    if (item.findtext(nightly.SPARKLE + "shortVersionString") != version
            or item.findtext(nightly.SPARKLE + "version") != str(build)
            or enclosure.get("url") != url or not enclosure.get(nightly.SPARKLE + "edSignature")
            or not size or enclosure.get("length") != str(size)):
        raise ValueError(f"Invalid {tag} feed or disk image")


def assets(folder, data):
    version = data["stable"]
    image = folder / f"Tether-{version}.dmg"
    feed = folder / "appcast.xml"
    archive = folder / "browser-cli" / f"tether-cli-tether-{version}.tgz"
    validate(ET.parse(feed).find("./channel/item"), "v" + version, version,
             data["stableBuild"], image.name, image.stat().st_size)
    if not archive.stat().st_size:
        raise ValueError("Empty CLI archive")
    return image, feed, archive


def git(*args):
    return subprocess.check_output(["git", *args], text=True).strip()


def run(mode):
    root = Path.cwd()
    sha = os.environ["GITHUB_SHA"]
    if git("rev-parse", "HEAD") != sha or git("status", "--porcelain", "--untracked-files=no"):
        raise ValueError("Expected a clean checkout at the dispatch SHA")
    data = versions.read(root)
    files = versions.sync(root, "promote")
    git("add", "--", *files)
    tree = git("write-tree")
    if mode != "plan" and tree != os.environ["RELEASE_TREE"]:
        raise ValueError("Versioned source differs from the release plan")
    if mode == "prepare":
        return
    name = candidate(sha, data)
    tag = "v" + data["nightly"]
    if mode == "plan":
        with open(os.environ["GITHUB_OUTPUT"], "a") as output:
            print(f"tree={tree}\nimage={name}\nversion={data['nightly']}", file=output)
        print(f"Promoting {name} at {sha} to {tag}")
        return
    if name != os.environ["NIGHTLY_IMAGE"]:
        raise ValueError("Nightly changed during signing")
    release = versions.read(root)
    files = assets(root / "build/release", release)
    git("commit", "-m", f"Release {tag} and start Nightly {release['nightly']}")
    # Neither ref moves if main advanced or tag creation is denied.
    git("push", "--atomic", "origin", "HEAD:refs/heads/main", f"HEAD:refs/tags/{tag}")
    nightly.gh("release", "create", tag, *files, "--verify-tag", "--latest",
               "--generate-notes", "--notes-start-tag", "v" + data["stable"],
               "--title", f"Tether {release['stable']}")


if __name__ == "__main__":
    if sys.argv[1:] not in (["plan"], ["prepare"], ["publish"]):
        sys.exit("Expected plan, prepare or publish")
    run(sys.argv[1])
