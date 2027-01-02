"""The comment with an app's pictures. Needs neither a browser nor a network."""

import json
from pathlib import Path
import subprocess
import tempfile
import unittest

from pictures import comment
from pictures.take import Camera, look_of

PNG = b"\x89PNG\r\n\x1a\n"
HEAD = "1234567890123456789012345678901234567890"


def change(title="Ride list", **more):
    return dict(dict(title=title, file="Home.swift", line=33, look="light", before="01-before.png", after="01-after.png"), **more)


def result(*changes, **more):
    return dict(dict(name="Rides", device="iphone", compared=True, count=9, changes=list(changes), errors={}), **more)


class Fake(comment.GitHub):
    """A repository on this computer, and a pull request with these comments."""

    def __init__(self, server, comments=(), head=HEAD):
        super().__init__("token", "someone/rides", "", str(server))
        self.comments, self.head, self.sent = list(comments), head, []

    def ask(self, path, method="GET", **body):
        if method != "GET":
            self.sent.append((method, path, body["body"]))
            return {}
        return self.comments if "/comments" in path else [dict(number=7, head=dict(sha=self.head))]


def pull_request(repository="someone/rides"):
    return dict(pull_request=dict(number=7, head=dict(sha=HEAD, repo=dict(full_name=repository))))


class CommentTests(unittest.TestCase):
    def setUp(self):
        work = tempfile.TemporaryDirectory()
        self.addCleanup(work.cleanup)
        self.folder, self.server = Path(work.name) / "pictures", Path(work.name) / "server"
        self.folder.mkdir()
        subprocess.run(["git", "init", "--quiet", "--bare", str(self.server / "someone/rides.git")], check=True)

    def write(self, result, app="Rides", picture=PNG):
        place = self.folder / app
        place.mkdir(exist_ok=True)
        (place / "pictures.json").write_text(json.dumps(result))
        for item in result["changes"]:
            for side in ("before", "after"):
                if side in item:
                    (place / Path(str(item[side])).name).write_bytes(picture)

    def git(self, *command):
        return subprocess.run(["git", *command], cwd=self.server / "someone/rides.git", check=True, capture_output=True, text=True).stdout.strip()

    def test_pictures_get_an_address_outside_every_branch(self):
        self.write(result(change()))
        github = Fake(self.server)
        github.tell(pull_request(), self.folder)
        kept = self.git("rev-parse", "refs/tether-preview/7")
        self.assertEqual(self.git("for-each-ref", "--format=%(refname)"), "refs/tether-preview/7")
        self.assertEqual(self.git("ls-tree", "-r", "--name-only", kept), "Rides/01-after.png\nRides/01-before.png")
        (method, path, text), = github.sent
        self.assertEqual((method, path), ("POST", "issues/7/comments"))
        self.assertIn(f'src="{self.server}/someone/rides/raw/{kept}/Rides/01-after.png"', text)
        self.assertIn("<b>1 of 9 pictures</b> on iPhone is not the same as before.", text)
        self.assertIn(HEAD[:7], text)

    def test_one_comment_is_kept_up_to_date(self):
        others = [dict(id=1, user=dict(type="User"), body=comment.MARK), dict(id=2, user=dict(type="Bot"), body="Coverage"),
                  dict(id=3, user=dict(type="Bot"), body=comment.MARK + "\n\nolder")]
        for shown in (result(change()), result()):
            self.write(shown)
            github = Fake(self.server, others)
            github.tell(pull_request(), self.folder)
            self.assertEqual([item[:2] for item in github.sent], [("PATCH", "issues/comments/3")])
        self.assertIn("Nothing looks different", github.sent[0][2])

    def test_no_news_is_no_comment(self):
        broken = dict(before="error: no", after="error: no")
        for quiet in (result(), result(errors=broken)):
            self.write(quiet)
            github = Fake(self.server)
            github.tell(pull_request(), self.folder)
            self.assertEqual(github.sent, [])
        self.assertEqual(self.git("for-each-ref"), "")

    def test_a_change_that_does_not_compile_is_news(self):
        self.write(result(errors=dict(after="Home.swift:3:1: error: cannot find '<b>' in scope")))
        github = Fake(self.server)
        github.tell(pull_request(), self.folder)
        self.assertIn("<pre>Home.swift:3:1: error: cannot find &#x27;&lt;b&gt;&#x27; in scope</pre>", github.sent[0][2])

    def test_without_an_earlier_version_every_picture_is_shown(self):
        new = change()
        del new["before"]
        for missing in (dict(compared=False), dict(errors=dict(before="error: no"))):
            text = comment.app(result(new, **missing), str)
            self.assertNotIn("Before", text)
            self.assertNotIn("Not there yet", text)
            self.assertIn("9 pictures on iPhone", text)

    def test_previews_that_come_go_and_stop(self):
        new, old = change("New"), change("Old")
        del new["before"], old["after"]
        stopped = dict(old, title="Stops", afterStopped="Fatal error: Index out of range")
        text = comment.app(result(new, old, stopped), str)
        for part in ("Not there yet", "Removed", "It stops as it opens.<br><code>Fatal error: Index out of range</code>"):
            self.assertEqual(text.count(part), 1)

    def test_a_long_list_is_folded(self):
        text = comment.app(result(*(change(f"Screen {number}") for number in range(100))), str)
        self.assertIn(f"<summary>{comment.ROWS - comment.OPEN_ROWS} more</summary>", text)
        self.assertIn(f"<p>{100 - comment.ROWS} more are in the files of the run.</p>", text)
        long = result(*(change("&" * 500, file="&" * 500) for _ in range(100)), name="&" * 500)
        text = comment.comment({str(number): long for number in range(comment.APPS)}, HEAD, lambda key, name: "https://example.com/" + "z" * 120)
        self.assertLess(len(text), 65536)
        self.assertIn("Tether</a>", text)

    def test_names_stay_texts(self):
        name = '<img src=x onerror=alert(1)>\n\n# @someone fixes #1 "'
        text = comment.comment({"Rides": result(change(name, file=name, look=name), name=name)}, HEAD, lambda key, picture: picture)
        self.assertNotIn("<img src=x", text)
        self.assertNotIn("@someone", text)
        self.assertNotIn("#1", text)
        self.assertNotIn("\n\n# ", text)

    def test_only_pictures_are_taken_over(self):
        bad = [(dict(after="../../x.png"), PNG), (dict(after="/etc/passwd"), PNG), (dict(after=["01-after.png"]), PNG), ({}, b"<svg>")]
        for more, picture in bad:
            self.write(result(change(**more)), picture=picture)
            github = Fake(self.server)
            with self.assertRaises((ValueError, TypeError)):
                github.tell(pull_request(), self.folder)
            self.assertEqual(github.sent, [])

    def test_links_are_not_followed(self):
        self.write(result(change()))
        secret = self.folder / "secret"
        secret.write_bytes(PNG + b"secret")
        picture = self.folder / "Rides/01-after.png"
        picture.unlink()
        picture.symlink_to(secret)
        with self.assertRaises(ValueError):
            comment.read(self.folder)

    def test_a_pull_request_from_a_fork_is_left_alone(self):
        self.write(result(change()))
        github = Fake(self.server)
        with self.assertRaises(PermissionError):
            github.tell(pull_request("somebody/rides"), self.folder)
        self.assertEqual(github.sent, [])

    def test_another_workflow_finds_the_pull_request_by_its_commit(self):
        self.write(result(change()))
        run = dict(workflow_run=dict(head_sha=HEAD, head_branch="main", head_repository=dict(owner=dict(login="somebody"))))
        github = Fake(self.server)
        github.tell(run, self.folder)
        self.assertEqual(github.sent[0][1], "issues/7/comments")
        newer = Fake(self.server, head="f" * 40)
        newer.tell(run, self.folder)
        self.assertEqual(newer.sent, [])


class CameraTests(unittest.IsolatedAsyncioTestCase):
    async def test_a_page_that_is_too_much_for_the_browser_costs_only_its_own_picture(self):
        class Failure(Exception):
            pass

        class Browser:
            connected = True

            def is_connected(self):
                return self.connected

        async def crash(*_):
            raise Failure("Page.evaluate: Target crashed\nCall log: ...")

        camera = Camera(Browser(), 0, "iphone", Failure)
        camera.run = crash
        self.assertEqual(await camera.picture("after", None, dict(id="Big"), "light"), (None, "Page.evaluate: Target crashed"))
        camera.browser.connected = False
        with self.assertRaises(Failure):
            await camera.picture("after", None, dict(id="Big"), "light")


class LookTests(unittest.TestCase):
    def test_looks(self):
        for name in ("light", "dark", "large-text", "fr", "zh-Hans"):
            self.assertEqual(look_of(name), name)
        for name in ("", "Dark mode", "../x"):
            with self.assertRaises(ValueError):
                look_of(name)


if __name__ == "__main__":
    unittest.main()
