"""Show the pictures that take.py has written: as a page beside them, or as a comment on a pull request.

    comment.py <folder with the pictures of each app, in a folder of its own>

For the comment it runs in GitHub Actions, in a job that may write to the repository. The pictures come
from another job, which may not, as that one has compiled and run the code of the pull request. So
nothing in the folder is trusted here: a picture has to be a PNG, and a text stays a text.

A comment can only show pictures that have an address. They go into a commit of their own, which
`refs/tether-preview/<number>` keeps. That is no branch: it is not listed, and a clone does not have it.
"""

import base64
import html
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.parse import quote
import urllib.error
import urllib.request

MARK = "<!-- tether-preview -->"
HOME = "https://github.com/ldakhoa/tether"
DEVICES = {"iphone": "iPhone", "ipad": "iPad", "iphone-duo": "iPhone Duo"}
LOOKS = {"light": "Light", "dark": "Dark", "large-text": "Large Text"}
# What a comment can hold, and what is worth looking through in one.
LENGTH, APPS, OPEN_ROWS, ROWS = 65_000, 10, 4, 60
LIST_BYTES, PICTURE_BYTES, TEXT = 1 << 20, 8 << 20, 2000
STYLE = """:root { color-scheme: light dark } body { font: 15px system-ui; max-width: 900px; margin: 40px auto; padding: 0 20px }
td, th { padding: 8px 12px; text-align: left; vertical-align: top } img { border: 1px solid #8884; border-radius: 12px }"""


def plain(text, limit=120):
    """A text in one line that mentions nobody and links nothing."""
    text = " ".join(str(text).split())
    return re.sub(r"([@#])", "\\1\u200b", html.escape(text if len(text) <= limit else text[:limit] + "…"))


def output(text):
    """What a compiler or an app has said. GitHub leaves mentions alone in it."""
    return f"<pre>{html.escape(str(text)[:TEXT])}</pre>"


def number(count, thing):
    return f"{count} {thing}" if count == 1 else f"{count} {thing}s"


def row(change, address):
    def side(name):
        if change.get(name):
            look = LOOKS.get(change["look"], change["look"])
            place = html.escape(address(change[name]))
            return f'<a href="{place}"><img src="{place}" width="200" alt="{plain(change["title"])}, {plain(look)}, {name}"></a>'
        if f"{name}Stopped" in change:
            return f"It stops as it opens.<br><code>{plain(change[name + 'Stopped'], 300)}</code>"
        return "Not there yet" if name == "before" else "Removed"

    where = f'<br><code>{plain(change["file"])}:{int(change["line"])}</code>' if change["file"] else "<br>The app as it opens"
    look = plain(LOOKS.get(change["look"], change["look"]))
    sides = "".join(f"<td>{side(name)}</td>" for name in change["sides"])
    return f'<tr><td><b>{plain(change["title"])}</b><br>{look}{where}</td>{sides}</tr>'


def table(rows, sides):
    heads = "".join(f"<th>{name.capitalize() if len(sides) > 1 else ''}</th>" for name in sides)
    return "\n".join([f"<table>\n<tr><th>Preview</th>{heads}</tr>", *rows, "</table>"])


def app(result, address, limit=ROWS):
    """What there is to say about one app, as HTML that is also Markdown."""
    errors, changes, device = result["errors"], result["changes"], DEVICES.get(result["device"], "iPhone")
    parts = [f"<h3>{plain(result['name'])}</h3>"]
    if "after" in errors:
        return "\n\n".join([*parts, "<p>Tether Preview cannot compile this version of the app.</p>", output(errors["after"])])
    compared = result["compared"] and "before" not in errors
    sides = ("before", "after") if compared else ("after",)
    count = number(result["count"], "picture")
    if not compared:
        parts.append(f"<p>{count} on {device}.</p>")
    elif changes:
        parts.append(f"<p><b>{len(changes)} of {count}</b> on {device} {'is' if len(changes) == 1 else 'are'} not the same as before.</p>")
    else:
        parts.append(f"<p>Nothing looks different: {count} on {device} {'is' if result['count'] == 1 else 'are'} the same as before.</p>")
    if "before" in errors:
        parts += ["<details><summary>Tether Preview cannot compile the version before it, so there is nothing to compare with.</summary>",
                  output(errors["before"]), "</details>"]
    rows = [row(dict(change, sides=sides), address) for change in changes[:limit]]
    if rows:
        parts.append(table(rows[:OPEN_ROWS], sides))
    if rows[OPEN_ROWS:]:
        parts += [f"<details><summary>{len(rows) - OPEN_ROWS} more</summary>", table(rows[OPEN_ROWS:], sides), "</details>"]
    if len(changes) > limit:
        parts.append(f"<p>{len(changes) - limit} more are in the files of the run.</p>")
    return "\n\n".join(parts)


def page(result):
    """All of it as a page to open from the folder that the pictures are in."""
    title = f"{html.escape(result['name'])} in Tether Preview"
    return (f'<!doctype html>\n<html lang="en">\n<meta charset="utf-8">\n<meta name="viewport" content="width=device-width">\n'
            f"<title>{title}</title>\n<style>{STYLE}</style>\n{app(result, lambda name: name)}\n</html>\n")


def read(folder):
    """The results of take.py below this folder that are what they should be, and their pictures."""
    results = {}
    for place in sorted(path for path in folder.iterdir() if path.is_dir() and not path.is_symlink())[:APPS]:
        listed = place / "pictures.json"
        if not re.fullmatch(r"\w[\w.-]*", place.name, re.A) or listed.is_symlink() or not listed.is_file() or listed.stat().st_size > LIST_BYTES:
            raise ValueError("Unexpected files.")
        found = json.loads(listed.read_text())
        changes = []
        for change in found["changes"]:
            kept = dict(title=str(change["title"]), file=str(change["file"]), line=int(change["line"]), look=str(change["look"]))
            for side in ("before", "after"):
                if f"{side}Stopped" in change:
                    kept[f"{side}Stopped"] = str(change[f"{side}Stopped"])
                if side not in change:
                    continue
                name = change[side]
                if not isinstance(name, str) or not re.fullmatch(r"[0-9]{2,5}-(before|after)\.png", name, re.A):
                    raise ValueError("Unexpected name of a picture.")
                picture = place / name
                if (picture.is_symlink() or not picture.is_file() or picture.stat().st_size > PICTURE_BYTES
                        or not picture.read_bytes().startswith(b"\x89PNG\r\n\x1a\n")):
                    raise ValueError(f"{name} is not a picture.")
                kept[side] = name
            changes.append(kept)
        results[place.name] = dict(
            name=str(found["name"]), device=str(found["device"]), compared=found["compared"] is True, count=int(found["count"]),
            changes=changes, errors={side: str(found["errors"][side]) for side in ("before", "after") if side in found["errors"]})
    return results


def worth_saying(result):
    """Whether someone should hear of it. An app that did not compile before either is no news."""
    return bool(result["changes"]) or "after" in result["errors"] and "before" not in result["errors"]


def comment(results, commit, address):
    """The whole comment. `address` takes the name of an app's folder and of a picture in it."""
    news = {key: result for key, result in results.items() if worth_saying(result)} or results
    foot = (f'<sub>Commit {plain(commit[:7])}, drawn by <a href="{HOME}/blob/main/docs/preview-pull-requests.md">Tether Preview</a> '
            f"without a Mac. Its SwiftUI is not Apple's, so a detail can look different on a device. "
            f'<a href="{HOME}">Tether</a> mirrors and controls iPhones, simulators and emulators, for you and for AI agents.</sub>')
    for limit in (ROWS, ROWS // 2, ROWS // 4, 0):
        apps = [app(result, lambda name, key=key: address(key, name), limit) for key, result in news.items()]
        text = "\n\n".join([MARK, *apps, foot])
        if len(text) <= LENGTH:
            break
    return text


class GitHub:
    def __init__(self, token, repository, api="https://api.github.com", server="https://github.com"):
        self.token, self.repository, self.api, self.server = token, repository, api, server

    def ask(self, path, method="GET", **body):
        request = urllib.request.Request(
            f"{self.api}/repos/{self.repository}/{path}", method=method, data=json.dumps(body).encode() if body else None,
            headers={"Authorization": f"Bearer {self.token}", "Accept": "application/vnd.github+json", "User-Agent": "tether-preview"})
        with urllib.request.urlopen(request, timeout=30) as answer:
            return json.load(answer)

    def pull_request(self, event):
        """The number and the commit of the pull request that the pictures are of, or None if there is a newer
        commit. In a `workflow_run` it is found by what GitHub says about the run, never by what the run says."""
        if run := event.get("workflow_run"):
            owner, branch = run["head_repository"]["owner"]["login"], run["head_branch"]
            found = self.ask(f"pulls?state=open&head={quote(f'{owner}:{branch}')}")
            return next(((pull["number"], run["head_sha"]) for pull in found if pull["head"]["sha"] == run["head_sha"]), None)
        pull = event["pull_request"]
        # GitHub gives a run for someone else's copy of the repository no right to write a comment.
        if (pull["head"]["repo"] or {}).get("full_name") != self.repository:
            raise PermissionError("This pull request comes from a fork, so its pictures are only in the files of the run.")
        return pull["number"], pull["head"]["sha"]

    def keep(self, number, folder, results):
        """Puts the pictures into a commit that only their own ref leads to. Returns its identifier."""
        with tempfile.TemporaryDirectory() as work:
            def git(*command):
                login = base64.b64encode(f"x-access-token:{self.token}".encode()).decode()
                # Not in the command, which every program on the computer can read.
                secret = {"GIT_CONFIG_COUNT": "1", "GIT_CONFIG_KEY_0": f"http.{self.server}/.extraheader",
                          "GIT_CONFIG_VALUE_0": f"Authorization: Basic {login}"}
                return subprocess.run(
                    ["git", "-c", "user.name=Tether Preview", "-c", "user.email=preview@example.com", *command],
                    cwd=work, env={**os.environ, **secret}, check=True, stdout=subprocess.PIPE, text=True).stdout.strip()

            names = [(key, change[side]) for key, result in results.items() for change in result["changes"][:ROWS]
                     for side in ("before", "after") if side in change]
            for key, name in names:
                (Path(work) / key).mkdir(exist_ok=True)
                (Path(work) / key / name).write_bytes((folder / key / name).read_bytes())
            git("init", "--quiet")
            git("add", "--", *sorted({key for key, _ in names}))
            git("commit", "--quiet", "--message", f"Pictures of pull request {number}")
            git("push", "--quiet", "--force", f"{self.server}/{self.repository}.git", f"HEAD:refs/tether-preview/{number}")
            return git("rev-parse", "HEAD")

    def earlier(self, number):
        """This action's comment on the pull request, if there is one."""
        for page in range(1, 31):
            comments = self.ask(f"issues/{number}/comments?per_page=100&page={page}")
            for item in comments:
                if item["user"]["type"] == "Bot" and item["body"].startswith(MARK):
                    return item["id"]
            if len(comments) < 100:
                return None
        return None

    def tell(self, event, folder):
        """Writes the comment, or brings the one that is there up to date. Returns what it did."""
        results = read(folder)
        if not results:
            return "There are no pictures."
        found = self.pull_request(event)
        if not found:
            return "The pull request has a newer commit, or is closed."
        number, commit = found
        before = self.earlier(number)
        if not before and not any(map(worth_saying, results.values())):
            return "Nothing looks different, so there is no comment."
        kept = self.keep(number, folder, results) if any(result["changes"] for result in results.values()) else ""
        text = comment(results, commit, lambda key, name: f"{self.server}/{self.repository}/raw/{kept}/{key}/{name}")
        if before:
            self.ask(f"issues/comments/{before}", "PATCH", body=text)
            return "The comment is up to date."
        self.ask(f"issues/{number}/comments", "POST", body=text)
        return "The pictures are in a comment."


def main():
    event = json.loads(Path(os.environ["GITHUB_EVENT_PATH"]).read_text())
    github = GitHub(os.environ["GITHUB_TOKEN"], os.environ["GITHUB_REPOSITORY"], os.environ["GITHUB_API_URL"], os.environ["GITHUB_SERVER_URL"])
    try:
        print(github.tell(event, Path(sys.argv[1])))
    except PermissionError as error:
        print(f"::notice::{error}")
    except (subprocess.CalledProcessError, urllib.error.HTTPError) as error:
        # Git has said why. GitHub's answer has nothing secret.
        print(error.read().decode(errors="replace") if isinstance(error, urllib.error.HTTPError) else "The pictures could not be kept.")
        print("::error::The comment was not written. Does this job have the permissions contents: write and pull-requests: write?")
        sys.exit(1)


if __name__ == "__main__":
    main()
