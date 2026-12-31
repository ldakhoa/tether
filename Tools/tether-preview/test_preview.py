"""Checks at the two HTTP boundaries, without opening a port or needing a compiler."""

import base64
import hashlib
import io
import json
import os
from pathlib import Path
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

import preview


PAGE = b"<html>app</html>"
NOTICES = b"App notices\n"
BUILD = hashlib.sha256(hashlib.sha256(PAGE).digest() + hashlib.sha256(NOTICES).digest()).hexdigest()


def response(data, mime, status=200, policy=preview.SANDBOX):
    headers = "Content-Type: %s\r\nContent-Length: %d\r\nContent-Security-Policy: %s" % (
        mime, len(data), policy)
    sock = Mock()
    sock.makefile.return_value = io.BytesIO(
        ("HTTP/1.1 %d Test\r\n%s\r\n\r\n" % (status, headers)).encode() + data)
    reply = preview.http.client.HTTPResponse(sock)
    reply.begin()
    return reply


class SwiftRunnerTests(unittest.TestCase):
    @patch("preview.http.client.HTTPConnection")
    def test_only_the_matching_viewer_and_notices_are_loaded(self, connect):
        client = connect.return_value
        client.getresponse.side_effect = [
            response(PAGE, "text/html"), response(NOTICES, "text/plain"),
            response(PAGE, "text/html"), response(b"Other notices", "text/plain"),
        ]
        self.assertEqual(preview.swift_snapshot(3211, BUILD), (PAGE, NOTICES))
        self.assertEqual([call.args for call in connect.call_args_list], [("127.0.0.1", 3211)] * 2)
        self.assertEqual([call.args for call in client.request.call_args_list],
                         [("GET", "/simulator"), ("GET", "/licenses.txt")])
        with self.assertRaisesRegex(ValueError, "different build"):
            preview.swift_snapshot(3211, BUILD)

    @patch("preview.http.client.HTTPConnection")
    def test_bad_build_id_is_rejected_before_connecting(self, connect):
        with self.assertRaisesRegex(ValueError, "build ID"):
            preview.swift_snapshot(3211, "../other")
        connect.assert_not_called()

    @patch("preview.http.client.HTTPConnection")
    def test_missing_notices_and_unexpected_responses(self, connect):
        client = connect.return_value
        client.getresponse.side_effect = [
            response(PAGE, "text/html"), response(b"missing", "text/plain", status=404),
            response(PAGE, "text/html", status=302), response(PAGE, "text/html", policy=""),
            response(PAGE, "text/plain"),
        ]
        for message in ("/licenses.txt", "/simulator", "sandbox", "/simulator"):
            with self.subTest(message=message), self.assertRaisesRegex(ValueError, message):
                preview.swift_snapshot(3211, BUILD)


class LaunchTests(unittest.TestCase):
    def test_portal_uses_browser_and_loopback_keeps_live(self):
        for options, mode, device in (
            ([], "live", "iphone-duo"),
            (["--portal-status", "status"], "browser", "iphone-duo"),
            (["--browser", "--device", "ipad"], "browser", "ipad"),
            (["--live", "--portal-status", "status"], "live", "iphone-duo"),
            (["--direct"], "direct", None),
        ):
            with self.subTest(options=options):
                args = preview.parse_args(["--demo", *options])
                self.assertEqual((args.mode, args.device), (mode, device))

    def test_agent_stays_on_loopback_live_and_only_one_mode_can_run(self):
        for options, reason in (
            (["--browser", "--agent"], "Use --agent with --live"),
            (["--portal-status", "status", "--agent"], "loopback-only"),
            (["--live", "--portal-status", "status", "--agent"], "loopback-only"),
            (["--browser", "--live"], "not allowed with argument"),
            (["--follow"], "Use --follow with --swift-port"),
        ):
            with self.subTest(options=options), patch("sys.stderr", new_callable=io.StringIO) as error:
                with self.assertRaises(SystemExit) as stopped:
                    preview.parse_args(["--demo", *options])
                self.assertEqual(stopped.exception.code, 2)
                self.assertIn(reason, error.getvalue())


class AppTests(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folder = Path(directory.name)

    def test_simulator_presets_use_the_same_build_and_licenses(self):
        bundle = Mock()
        bundle.namelist.return_value = []
        bundle.read.return_value = b"preview"
        app = ("swift", "Rounds", BUILD, PAGE, preview.SANDBOX, NOTICES)
        for device, model in ((None, None), ("iphone", "phone"), ("iphone-duo", "duo"), ("ipad", "tablet")):
            with self.subTest(device=device):
                files = preview.responses(bundle, app, None, device)
                config = json.loads(files["/preview.json"][0])
                self.assertEqual(config.get("device"), model)
                self.assertEqual(config["build"], BUILD)
                for path in ("/simulator", "/licenses.txt"):
                    self.assertIs(files[f"/builds/{BUILD}{path}"], files[path])
                    self.assertNotIn("/builds/" + "0" * 64 + path, files)
        other = ("demo", "Lakeside", BUILD, PAGE, preview.HTML_POLICY, None)
        files = preview.responses(bundle, other, None, "iphone-duo")
        self.assertNotIn(f"/builds/{BUILD}/licenses.txt", files)

    def test_browser_window_keeps_the_original_build_and_notices(self):
        bundle = Mock()
        bundle.namelist.return_value = []
        bundle.read.return_value = b"preview"
        page = b'<!doctype html><head></head><body><iframe scrolling="no" title="App"></iframe></body>'
        app = ("swift", "Rounds", BUILD, page, preview.SANDBOX, NOTICES)
        path = f"/builds/{BUILD}/window"
        files = preview.responses(bundle, app, None, "iphone-duo", browser=True)
        self.assertEqual(json.loads(files["/preview.json"][0]), {
            "kind": "swift", "build": BUILD, "name": "Rounds", "device": "duo",
            "reviewToken": None, "swiftWindow": True,
        })
        self.assertEqual(files["/simulator"], (page, "text/html", preview.SANDBOX))
        self.assertEqual(files[f"/builds/{BUILD}/simulator"], files["/simulator"])
        self.assertEqual(files["/licenses.txt"], (NOTICES, "text/plain", preview.SANDBOX))
        self.assertEqual(files[path][1:], ("text/html", preview.SANDBOX))
        self.assertEqual(files[path][0].replace(preview.WINDOW_STYLE, b""), page)
        self.assertNotIn("/window", files)
        self.assertNotIn(path, preview.responses(bundle, app, None, "iphone-duo", "live"))
        self.assertNotIn(path, preview.responses(bundle, app, None, "iphone-duo"))

    def test_browser_window_accepts_implicit_html_head(self):
        bundle = Mock()
        bundle.namelist.return_value = []
        bundle.read.return_value = b"preview"
        for prefix in (b"<!doctype html>", b"\xef\xbb\xbf\n<!DOCTYPE HTML>", b""):
            with self.subTest(prefix=prefix):
                page = prefix + b'<meta charset="utf-8"><title>Viewer</title><iframe></iframe>'
                app = ("swift", "Rounds", BUILD, page, preview.SANDBOX, NOTICES)
                files = preview.responses(bundle, app, None, "iphone-duo", browser=True)
                window = files[f"/builds/{BUILD}/window"][0]
                self.assertTrue(window.startswith(prefix))
                self.assertEqual(window.replace(preview.WINDOW_STYLE, b""), page)
                self.assertEqual(window.count(preview.WINDOW_STYLE), 1)
                self.assertEqual(files["/simulator"][0], page)

    def test_portal_hashes_only_packaged_viewer_code(self):
        bundle = Mock()
        bundle.namelist.return_value = []
        page = b'<style>body{}</style><script type="module">start()</script>'
        bundle.read.side_effect = {"portal.html": page, "preview.html": b"local"}.__getitem__
        app = ("swift", "</script>untrusted", BUILD, PAGE, preview.SANDBOX, NOTICES)
        self.assertEqual(preview.responses(bundle, app, None)["/"], (b"local", "text/html", preview.TETHER_POLICY))
        files = preview.responses(bundle, app, None, portal=True)
        content, mime, policy = files["/"]
        self.assertEqual((content, mime), (page, "text/html"))
        for tag, data in (("style", b"body{}"), ("script", b"start()")):
            digest = base64.b64encode(hashlib.sha256(data).digest()).decode()
            self.assertIn(f"{tag}-src 'self' 'sha256-{digest}'", policy)
        self.assertNotIn("unsafe-inline", policy)
        self.assertEqual(files["/simulator"], (PAGE, "text/html", preview.SANDBOX))
        self.assertEqual(files["/licenses.txt"], (NOTICES, "text/plain", preview.SANDBOX))

    def test_html_is_one_regular_file(self):
        page = self.folder / "Counter.html"
        page.write_bytes(PAGE)
        args = SimpleNamespace(swift_port=None, demo=False, html=page, name=None)
        kind, name, _, content, policy, notices = preview.load_app(args, None)
        self.assertEqual((kind, name, content, notices), ("html", "Counter", PAGE, None))
        self.assertIn("wasm-unsafe-eval", policy)
        self.assertIn("connect-src 'none'", policy)
        args.html = self.folder / "Other.html"
        args.html.symlink_to(page)
        with self.assertRaises(OSError):
            preview.load_app(args, None)
        args.html = self.folder / "App.swift"
        with self.assertRaisesRegex(ValueError, "HTML"):
            preview.load_app(args, None)

    @patch.dict(os.environ, {"CODEX_ENVIRONMENT_ID": "test"})
    def test_off_machine_access_requires_current_matching_private_status(self):
        self.assertIsNone(preview.portal_origin(None, 3000))
        path = self.folder / "status"
        portal = dict(protocol="http", port=3000, url="https://example.com")
        status = dict(environment_id="test", observations_current=True, portals=[portal])
        path.write_text(json.dumps(status))
        path.chmod(0o600)
        self.assertEqual(preview.portal_origin(path, 3000), portal["url"])
        for changed in (dict(observations_current=False), dict(portals_error="offline"),
                        dict(environment_id="another"), dict(portals=[portal, portal]),
                        dict(portals=[dict(portal, url="http://example.com")]),
                        dict(portals=[dict(portal, port=3333)])):
            path.write_text(json.dumps(dict(status, **changed)))
            with self.subTest(changed=changed), self.assertRaises(ValueError):
                preview.portal_origin(path, 3000)
        path.write_text(json.dumps(status))
        path.chmod(0o644)
        with self.assertRaisesRegex(ValueError, "private"):
            preview.portal_origin(path, 3000)
        path.chmod(0o600)
        os.utime(path, (1, 1))
        with self.assertRaisesRegex(ValueError, "fresh"):
            preview.portal_origin(path, 3000)

    def request(self, path, head=False, host="localhost:3000", review=None, token="test",
                origin="http://localhost:3000", screens=None, screen_token="", extra="", portal=True, follower=None):
        server = SimpleNamespace(hosts={"localhost:3000": "http://localhost:3000", "preview.example": "https://preview.example"},
                                 reviews=self.folder,
                                 screens=screens, screen_token="screen", follower=follower,
                                 build=BUILD, review_token="test", files={"/simulator": (PAGE, "text/html", preview.SANDBOX)})
        if not portal:
            del server.hosts["preview.example"]
        method, body = ("HEAD" if head else "GET", b"") if review is None else ("POST", json.dumps(review).encode())
        raw = (f"{method} {path} HTTP/1.1\r\nHost: {host}\r\n{extra}Origin: {origin}\r\n"
               f"X-Tether-Review: {token}\r\nX-Tether-Screen: {screen_token}\r\n"
               f"Content-Type: application/json\r\nContent-Length: {len(body)}\r\n\r\n")
        sock = Mock()
        sock.makefile.return_value = io.BytesIO(raw.encode() + body)
        preview.PreviewHandler(sock, ("127.0.0.1", 3000), server)
        reply = b"".join(c.args[0] for c in sock.sendall.call_args_list)
        return int(reply.split()[1]), reply.partition(b"\r\n\r\n")[2]

    def test_cloud_viewer_uses_only_the_configured_https_portal(self):
        host = "codex-portals.api.openai.com"
        forwarded = "X-Forwarded-Host: preview.example\r\n"
        proto = "X-Forwarded-Proto: https\r\n"
        headers = forwarded + proto
        route = dict(host=host, extra=headers, origin="https://preview.example")
        self.assertEqual(self.request("/simulator", **route), (200, PAGE))
        for change in (dict(portal=False), dict(host="other.example"), dict(extra=forwarded),
                       dict(extra=proto), dict(extra=headers + forwarded), dict(extra=headers + proto),
                       dict(extra=headers + "Host: preview.example\r\n"),
                       dict(extra=headers.replace("https", "http")),
                       dict(extra=headers.replace("preview.example", "localhost:3000")),
                       dict(extra=headers.replace("preview.example", "other.example"))):
            with self.subTest(change=change):
                self.assertEqual(self.request("/simulator", **{**route, **change})[0], 403)

        screen = Mock()
        screen.request.return_value = (b"frame", "image/jpeg")
        args = dict(route, review={"action": "frame"}, screens=screen, screen_token="screen")
        for change in (dict(origin="http://localhost:3000"), dict(screen_token="wrong"),
                       dict(review={"action": "watch"})):
            self.assertEqual(self.request("/screen", **{**args, **change})[0], 403)
        screen.request.assert_not_called()
        screen.watch.assert_not_called()
        self.assertEqual(self.request("/screen", **args), (200, b"frame"))

    def test_cancelled_display_response_is_not_retried(self):
        screen = Mock()
        screen.request.return_value = (b"frame", "image/jpeg")
        raw = (b"POST /screen HTTP/1.1\r\nHost: localhost:3000\r\nOrigin: http://localhost:3000\r\n"
               b"X-Tether-Screen: screen\r\nContent-Type: application/json\r\nContent-Length: 2\r\n\r\n{}")
        server = SimpleNamespace(hosts={"localhost:3000": "http://localhost:3000"},
                                 files={}, screens=screen, screen_token="screen")
        for failure in ([BrokenPipeError()], [None, ConnectionResetError()]):
            with self.subTest(failure=failure):
                sock = Mock()
                sock.makefile.return_value = io.BytesIO(raw)
                sock.sendall.side_effect = failure
                preview.PreviewHandler(sock, ("127.0.0.1", 3000), server)
                self.assertEqual(sock.sendall.call_count, len(failure))

    def test_only_selected_content_is_available(self):
        self.assertEqual(self.request("/simulator?device=tablet"), (200, PAGE))
        self.assertEqual(self.request("/simulator", head=True), (200, b""))
        self.assertEqual(self.request("/builds/other/simulator", head=True), (404, b""))
        self.assertEqual(self.request("/simulator", host="example.com")[0], 403)
        for path in ("/app.wasm", "/config.json", "/../preview.py", "/ws", "/reviews"):
            self.assertEqual(self.request(path)[0], 404)

    def test_a_followed_app_is_there_for_the_visitors_browser(self):
        follower = Mock(parts={"/parts/2": dict(kind="app", code="d2FzbQ==", forget=[])})
        follower.edits.side_effect = lambda version, server=None: dict(
            dict(server=server) if server else {}, version=version + 1)
        for path, reply in (("/edits?after=4", (200, b'{"version": 5}')), ("/edits", (200, b'{"version": 1}')),
                            ("/edits?after=4&server=0a", (200, b'{"server": "0a", "version": 5}')),
                            ("/edits?after=x", (200, b'{"version": 1}')), ("/parts/2", (200, b"d2FzbQ==")),
                            ("/parts/3", (404, b""))):
            with self.subTest(path=path):
                self.assertEqual(self.request(path, follower=follower), reply)
                self.assertEqual(self.request(path)[0], 404)
                self.assertEqual(self.request(path, follower=follower, host="example.com")[0], 403)
        app = ("swift", "Rounds", BUILD, PAGE, preview.SANDBOX, NOTICES)
        bundle = Mock()
        bundle.namelist.return_value = []
        bundle.read.return_value = b"preview"
        for follows, shown in ((True, True), (False, None)):
            files = preview.responses(bundle, app, None, "iphone", browser=True, follows=follows)
            self.assertEqual(json.loads(files["/preview.json"][0]).get("follows"), shown)

    def test_display_commands_only_reach_the_live_provider_on_the_original_page(self):
        screen = Mock()
        screen.request.return_value = (b"frame", "image/jpeg")
        body = {"build": BUILD, "action": "frame"}
        self.assertEqual(self.request("/screen", review=body)[0], 404)
        self.assertEqual(self.request("/screen", review=body, screens=screen)[0], 403)
        args = dict(review=body, screens=screen, screen_token="screen")
        self.assertEqual(self.request("/agent", **args)[0], 404)
        self.assertEqual(self.request("/screen", origin="null", **args)[0], 403)
        self.assertEqual(self.request("/screen", host="example.com", **args)[0], 403)
        screen.request.assert_not_called()
        self.assertEqual(self.request("/screen", **args), (200, b"frame"))
        screen.request.assert_called_once_with(body)
        screen.request.side_effect = RuntimeError("app content")
        self.assertEqual(self.request("/screen", **args), (503, b""))

    def test_only_loopback_can_watch_tabs_and_a_busy_watch_can_retry(self):
        screen = Mock()
        body = dict(action="watch", build=BUILD, tab="a" * 32)
        args = dict(review=body, screens=screen, screen_token="screen")
        self.assertEqual(self.request("/screen", review=body, screens=screen)[0], 403)
        self.assertEqual(self.request("/screen", host="preview.example",
                                      origin="https://preview.example", **args)[0], 403)
        screen.watch.assert_not_called()
        screen.watch.side_effect = [True, False]
        self.assertEqual(self.request("/screen", **args), (204, b""))
        self.assertEqual(self.request("/screen", **args), (202, b""))
        screen.request.assert_not_called()

    def test_review_needs_the_origin_token_and_build_and_stays_private(self):
        report = {"build": BUILD, "notes": [{"text": "Undo the last item", "shapes": []}]}
        for change in (dict(token="other"), dict(origin="null"), dict(origin="https://example.com")):
            self.assertEqual(self.request("/reviews", review=report, **change)[0], 403)
        for invalid in (dict(report, build="other"), dict(report, notes=[]), dict(report, notes=[1])):
            self.assertEqual(self.request("/reviews", review=invalid)[0], 400)
        self.assertEqual(list(self.folder.iterdir()), [])
        with patch("builtins.print"):
            status, body = self.request("/reviews", review=report)
        self.assertEqual(status, 201)
        file = self.folder / json.loads(body)["file"]
        self.assertEqual(json.loads(file.read_text()), report)
        self.assertEqual(file.stat().st_mode & 0o077, 0)
        self.assertEqual(self.request("/" + file.name)[0], 404)


if __name__ == "__main__":
    unittest.main()
