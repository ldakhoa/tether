"""Show one self-contained browser app in Tether, without a Mac or a device host."""

import argparse
import base64
import hashlib
import http.client
import json
import os
from pathlib import Path
import re
import secrets
import signal
import stat
import sys
import tempfile
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import urlsplit
from zipfile import ZipFile

PAGE_LIMIT = 256 << 20
NOTICES_LIMIT = 16 << 20
REVIEW_LIMIT = 1 << 20
# Longer than the runner holds a request for the next edit.
RUNNER_SECONDS = 30
TETHER_POLICY = (
    "default-src 'none'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; "
    "connect-src 'self'; worker-src 'self'; frame-src 'self'; media-src blob:; base-uri 'none'; form-action 'none'"
)
SANDBOX = "sandbox allow-scripts; connect-src 'none'; base-uri 'none'; form-action 'none'"
# Window mode has a toolbar outside the app. Give its space to the app at every
# display size. Only the sandboxed window gets this stylesheet, never Tether.
WINDOW_STYLE = b"""<style>
body.simulator.fluid > .preview-toolbar, body > #controls { display:none !important }
body.simulator.fluid > .preview-stage {
  position:fixed !important; inset:0 !important; width:100% !important; height:100% !important;
  padding:0 !important; margin:0 !important;
}
</style>"""
HTML_POLICY = (
    SANDBOX + "; default-src 'none'; script-src 'unsafe-inline' 'wasm-unsafe-eval'; "
    "style-src 'unsafe-inline'; font-src data:; img-src data: blob:; media-src data: blob:"
)
ASSET_TYPES = {
    ".css": "text/css", ".js": "text/javascript", ".png": "image/png",
    ".svg": "image/svg+xml", ".txt": "text/plain", ".bin": "application/octet-stream",
}


def read_file(path, limit, *, private=False):
    with os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb") as f:
        info = os.fstat(f.fileno())
        if not stat.S_ISREG(info.st_mode) or not 0 < info.st_size <= limit:
            raise ValueError("Expected a nonempty regular file within the size limit.")
        if private and (
            info.st_uid != os.geteuid() or info.st_nlink != 1 or info.st_mode & 0o077
            or not 0 <= time.time() - info.st_mtime <= 30
        ):
            raise ValueError("Use a fresh private portal status file.")
        data = f.read(info.st_size + 1)
        if len(data) != info.st_size:
            raise ValueError("Input changed while reading.")
        return data


def portal_origin(path, port):
    """Only a fresh, unambiguous owner HTTP preview can opt into a non-loopback bind."""
    if path is None:
        return None
    status = json.loads(read_file(path, 16384, private=True))
    environment = os.environ.get("CODEX_ENVIRONMENT_ID")
    if (
        not environment or not isinstance(status, dict) or not port
        or status.get("environment_id") != environment
        or status.get("observations_current") is not True or status.get("portals_error")
        or not isinstance(status.get("portals"), list) or len(status["portals"]) != 1
    ):
        raise ValueError("No current HTTP preview for this environment.")
    portal = status["portals"][0]
    if (
        not isinstance(portal, dict) or portal.get("protocol") != "http"
        or portal.get("port") != port or not isinstance(portal.get("url"), str)
    ):
        raise ValueError("HTTP preview port does not match.")
    url = urlsplit(portal["url"])
    if (url.scheme != "https" or not url.hostname or url.username is not None
            or url.password is not None or url.path not in ("", "/") or url.query or url.fragment):
        raise ValueError("Expected a private HTTPS preview origin.")
    return "https://" + url.netloc


def runner_asset(port, path, mime, limit):
    """Read a fixed public endpoint on the selected local runner. Never follow redirects."""
    connection = http.client.HTTPConnection("127.0.0.1", port, timeout=RUNNER_SECONDS)
    try:
        connection.request("GET", path)
        reply = connection.getresponse()
        if (reply.status != 200 or not reply.getheader("Content-Type") or reply.headers.get_content_type() != mime
                or reply.getheader("Transfer-Encoding") or reply.getheader("Content-Encoding")
                or reply.length is None or not 0 < reply.length <= limit):
            raise ValueError(f"Expected the Swift preview runner's {path} response.")
        policy = reply.getheader("Content-Security-Policy", "")
        if policy != SANDBOX:
            raise ValueError(f"Missing preview sandbox on {path}.")
        return reply.read()
    finally:
        connection.close()


def swift_snapshot(port, build_id):
    """Pin the viewer and its notices together, even if the runner updates between GETs."""
    if not re.fullmatch("[0-9a-f]{64}", build_id):
        raise ValueError("Expected the Swift runner's 64-character build ID.")
    viewer = runner_asset(port, "/simulator", "text/html", PAGE_LIMIT)
    notices = runner_asset(port, "/licenses.txt", "text/plain", NOTICES_LIMIT)
    actual = hashlib.sha256(hashlib.sha256(viewer).digest() + hashlib.sha256(notices).digest())
    if actual.hexdigest() != build_id:
        raise ValueError("The runner is serving a different build. Check the port and build ID.")
    return viewer, notices


def load_app(args, bundle):
    if args.swift_port is not None:
        page, notices = swift_snapshot(args.swift_port, args.build_id)
        return "swift", args.name or "SwiftUI", args.build_id, page, SANDBOX, notices
    if args.demo:
        page = bundle.read("lakeside.html")
        name = "Lakeside"
    else:
        if args.html.suffix.lower() not in (".html", ".htm"):
            raise ValueError("Select a self-contained HTML file, including its WebAssembly runtime.")
        page = read_file(args.html, PAGE_LIMIT)
        name = args.html.stem
    return ("demo" if args.demo else "html", args.name or name,
            hashlib.sha256(page).hexdigest(), page, HTML_POLICY, None)


def viewer_page(bundle, portal):
    if not portal:
        return bundle.read("preview.html"), "text/html", TETHER_POLICY
    page = bundle.read("portal.html")
    policy = TETHER_POLICY
    # Hash only the packaged UI. App bytes, names and tokens never enter this document.
    for tag, opening in (("script", b'<script type="module">'), ("style", b"<style>")):
        _, found, rest = page.partition(opening)
        content, closed, _ = rest.partition(f"</{tag}>".encode())
        if not found or not content or not closed:
            raise ValueError(f"Missing portal {tag}")
        digest = base64.b64encode(hashlib.sha256(content).digest()).decode("ascii")
        policy = policy.replace(f"{tag}-src 'self'", f"{tag}-src 'self' 'sha256-{digest}'")
    return page, "text/html", policy


def responses(bundle, app, review_token, device=None, screen_token=None, agent=None, *, portal=False, browser=False,
              follows=False):
    kind, name, build, page, policy, notices = app
    config = {"kind": kind, "name": name, "build": build, "reviewToken": review_token}
    if screen_token:
        config["screenToken"] = screen_token
    if agent:
        config["agent"] = agent.setup()
    if follows:
        config["follows"] = True
    if device:
        config["device"] = {"iphone": "phone", "iphone-duo": "duo", "ipad": "tablet"}[device]
    files = {
        "/": viewer_page(bundle, portal),
        "/simulator": (page, "text/html", policy),
    }
    if browser and kind == "swift":
        # Preserve the original snapshot and its notices at their verified URLs.
        # The extra stylesheet stays in the same opaque sandbox as the runner.
        # The Cloud runner omits both head tags. Keep standards mode and apply
        # the style before the viewer measures the available height.
        doctype = re.match(br"(?:\xef\xbb\xbf)?\s*<!doctype\s+html\s*>", page, re.IGNORECASE)
        start = doctype.end() if doctype else 0
        window = b"".join((page[:start], WINDOW_STYLE, memoryview(page)[start:]))
        files[f"/builds/{build}/window"] = (window, "text/html", policy)
        config["swiftWindow"] = True
    files["/preview.json"] = (json.dumps(config).encode(), "application/json", TETHER_POLICY)
    if notices:
        files["/licenses.txt"] = (notices, "text/plain", SANDBOX)
    # A simulator installs a reference to this immutable build. Serving it by
    # digest keeps a restarted server from launching different bytes in its place.
    for path in ("/simulator", "/licenses.txt"):
        if path in files:
            files[f"/builds/{build}{path}"] = files[path]
    for item in bundle.namelist():
        if item.startswith("assets/") or item in ("THIRD-PARTY-LICENSES.txt", "LICENSE.txt"):
            files["/" + item] = (bundle.read(item), ASSET_TYPES[Path(item).suffix], TETHER_POLICY)
    return files


class PreviewHandler(BaseHTTPRequestHandler):
    timeout = 30

    def log_message(self, *_):
        pass  # URLs and review notes are private.

    def respond(self, data=b"", mime="text/plain", policy=TETHER_POLICY, status=200):
        self.send_response(status)
        self.send_header("Content-Type", mime + ("; charset=utf-8" if mime.startswith("text/") else ""))
        self.send_header("Content-Length", str(len(data)))
        self.send_header("Content-Security-Policy", policy)
        self.send_header("Referrer-Policy", "no-referrer")
        self.send_header("X-Content-Type-Options", "nosniff")
        self.send_header("Cache-Control", "private, no-store, no-transform")
        self.send_header("Cross-Origin-Resource-Policy", "same-origin")
        self.send_header("Permissions-Policy", "camera=(), microphone=(), geolocation=()")
        if "/licenses.txt" in self.server.files:
            self.send_header("Link", '<./licenses.txt>; rel="license"')
        try:
            self.end_headers()
            if self.command != "HEAD":
                self.wfile.write(data)
        except ConnectionError:
            # Closing a tab cancels pending frames and agent polls mid-response.
            self.close_connection = True

    def viewer_host(self):
        """Cloud rewrites Host. Only a verified portal adds an HTTPS entry to hosts."""
        hosts = self.headers.get_all("Host", [])
        if len(hosts) != 1:
            return None
        host = hosts[0]
        if host != "codex-portals.api.openai.com":
            return host
        forwarded = self.headers.get_all("X-Forwarded-Host", [])
        if len(forwarded) != 1 or self.headers.get_all("X-Forwarded-Proto") != ["https"]:
            return None
        if self.server.hosts.get(forwarded[0]) != "https://" + forwarded[0]:
            return None
        return forwarded[0]

    def do_GET(self):
        if self.viewer_host() not in self.server.hosts:
            return self.respond(status=403)
        path, _, query = self.path.partition("?")
        asset = self.server.files.get(path) or self.edits(path, query)
        if not asset:
            return self.respond(status=404)
        self.respond(*asset)

    def edits(self, path, query):
        """What an app that runs in the visitor's browser is made of, while its source is followed."""
        follower = getattr(self.server, "follower", None)
        if not follower:
            return None
        if path == "/edits":
            known = re.fullmatch("after=([0-9]{1,9})(?:&server=([0-9a-f]{1,32}))?", query)
            answer = follower.edits(int(known[1]), known[2]) if known else follower.edits(0)
            return json.dumps(answer).encode(), "application/json"
        part = follower.parts.get(path)
        return part and (part["code"].encode(), "text/plain")

    do_HEAD = do_GET

    def do_POST(self):
        live = self.path == "/screen" and getattr(self.server, "screens", None)
        agent = self.path == "/agent" and getattr(self.server, "agent", None)
        if not (live or agent) and (self.path != "/reviews" or not self.server.reviews):
            return self.respond(status=404)
        host = self.viewer_host()
        header, token = (("X-Tether-Screen", self.server.screen_token) if live or agent
                         else ("X-Tether-Review", self.server.review_token))
        if (host not in self.server.hosts or self.headers.get("Origin") != self.server.hosts[host]
                or self.headers.get(header) != token):
            return self.respond(status=403)
        length = self.headers.get("Content-Length", "")
        limit = 65536 if live else REVIEW_LIMIT * (8 if getattr(self.server, "screens", None) else 1)
        if (self.headers.get_content_type() != "application/json" or self.headers.get("Transfer-Encoding")
                or not re.fullmatch("[0-9]{1,7}", length)
                or not 0 < int(length) <= limit):
            return self.respond(status=400)
        try:
            review = json.loads(self.rfile.read(int(length)))
            if agent:
                if not isinstance(review, dict):
                    return self.respond(status=400)
                return self.respond(json.dumps(agent.exchange(review)).encode(), "application/json")
            if live:
                try:
                    if isinstance(review, dict) and review.get("action") == "watch":
                        if not self.server.hosts[host].startswith("http://"):
                            return self.respond(status=403)
                        news = live.watch(review, self.connection)
                        if isinstance(news, dict):
                            return self.respond(json.dumps(news).encode(), "application/json")
                        return self.respond(status=204 if news else 202)
                    self.respond(*live.request(review))
                except RuntimeError:
                    self.respond(status=503)
                return
            if (not isinstance(review, dict) or review.get("build") != self.server.build
                    or not isinstance(review.get("notes"), list) or not review["notes"]
                    or not all(isinstance(note, dict) and isinstance(note.get("text"), str)
                               and isinstance(note.get("shapes"), list) for note in review["notes"])):
                return self.respond(status=400)
            # No user-controlled filenames, overwrites, or HTTP access to the saved notes.
            with tempfile.NamedTemporaryFile("w", dir=self.server.reviews, prefix="review-",
                                             suffix=".json", delete=False) as out:
                json.dump(review, out, indent=2)
                out.write("\n")
            name = Path(out.name).name
            print(f"Saved {name}", flush=True)
            self.respond(json.dumps({"file": name}).encode(), "application/json", status=201)
        except (ValueError, RecursionError):
            self.respond(status=400)
        except OSError:
            self.respond(status=500)


def follow(port, server):
    """Read the app and its later versions from the runner."""
    from follow import Follower
    follower = Follower(lambda path, mime: runner_asset(port, path, mime, PAGE_LIMIT), server.screens)
    if server.screens:
        server.screens.follower = follower
    else:
        server.follower = follower
    follower.start()


def serve(args, bundle):
    app = load_app(args, bundle)
    token = secrets.token_urlsafe(32) if args.reviews else None
    screen_token = secrets.token_urlsafe(32) if args.mode == "live" else None
    portal = portal_origin(args.portal_status, args.port)
    address = "0.0.0.0" if portal else "127.0.0.1"
    with ThreadingHTTPServer((address, args.port), PreviewHandler) as server:
        port = server.server_port
        server.hosts = {f"{name}:{port}": f"http://{name}:{port}" for name in ("127.0.0.1", "localhost")}
        if portal:
            server.hosts[urlsplit(portal).netloc] = portal
        server.build = app[2]
        server.reviews = args.reviews
        server.review_token = token
        if args.reviews:
            args.reviews.mkdir(mode=0o700, parents=True, exist_ok=True)
            info = args.reviews.lstat()
            if not stat.S_ISDIR(info.st_mode) or info.st_uid != os.geteuid() or info.st_mode & 0o077:
                raise ValueError("Use a private review directory owned by you (mode 0700).")
        url = portal or f"http://127.0.0.1:{port}"
        server.screen_token = screen_token
        server.screens = server.agent = server.follower = None
        if screen_token:
            from render import Screens
            # The renderer always uses our own listener, even for an owner portal.
            server.screens = Screens(app[0], server.build, port, bundle.read("accessibility.js").decode())
        try:
            if args.agent:
                from agent import Agent
                server.agent = Agent()
                print(f"Agent socket    {server.agent.path}", flush=True)
            server.files = responses(bundle, app, token, args.device, screen_token, server.agent,
                                     portal=bool(portal), browser=args.mode == "browser",
                                     follows=args.follow and args.mode != "live")
            if args.follow:
                follow(args.swift_port, server)
            print(f"Tether Preview  {url}/", flush=True)
            server.serve_forever()
        finally:
            if server.agent:
                server.agent.close()
            if server.screens:
                server.screens.close()


def parse_args(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    source = parser.add_mutually_exclusive_group(required=True)
    source.add_argument("--swift-port", type=int, help="port of the running local SwiftUI preview")
    source.add_argument("--html", type=Path, help="one self-contained HTML app with inline assets")
    source.add_argument("--demo", action="store_true", help="try the Lakeside WebAssembly sample")
    parser.add_argument("--build-id", help="required with --swift-port, from the runner's build command")
    parser.add_argument("--follow", action="store_true",
                        help="load edits into the running app (set by the runner's watch command)")
    parser.add_argument("--port", type=int, default=0, help="Tether port (default: free loopback port)")
    parser.add_argument("--name", help="app name in the title bar")
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--live", dest="mode", action="store_const", const="live",
                      help="use the Live renderer for recording and local tools (needs Playwright and Chromium)")
    mode.add_argument("--browser", dest="mode", action="store_const", const="browser",
                      help="run the app inside Tether's device frame in your browser (default for owner previews)")
    mode.add_argument("--direct", dest="mode", action="store_const", const="direct",
                      help="embed the app directly in a smaller viewer without a screen provider")
    parser.add_argument("--agent", action="store_true",
                        help="let local agents read, tap and fold the selected Live app through a private socket")
    parser.add_argument("--device", choices=("iphone", "iphone-duo", "ipad"),
                        help="start the selected browser simulator with this build installed")
    parser.add_argument("--reviews", type=Path, help="allow explicit review saves to a private directory")
    parser.add_argument("--portal-status", type=Path, help="fresh private status for an owner-only HTTP preview")
    args = parser.parse_args(argv)
    if args.mode is None:
        args.mode = "browser" if args.portal_status else "live"
    if args.agent and args.portal_status:
        parser.error("Agent access is loopback-only. Use the browser on the Cloud desktop.")
    if args.agent and args.mode != "live":
        parser.error("Use --agent with --live.")
    if args.follow and args.swift_port is None:
        parser.error("Use --follow with --swift-port.")
    if args.mode != "direct" and not args.device:
        args.device = "iphone-duo"
    if (args.swift_port is None) != (args.build_id is None):
        parser.error("Use --swift-port and --build-id together.")
    if ((args.port != 0 and not 1024 <= args.port <= 65535)
            or (args.swift_port is not None and not 1024 <= args.swift_port <= 65535)):
        parser.error("Use ports from 1024 to 65535.")
    return args


def main():
    if sys.argv[1:2] == ["mcp"]:
        from agent import stdio
        return stdio()
    args = parse_args(sys.argv[1:])
    os.umask(0o077)
    signal.signal(signal.SIGTERM, signal.default_int_handler)
    try:
        with ZipFile(sys.argv[0]) as bundle:
            serve(args, bundle)
    except (ValueError, OSError, http.client.HTTPException, RecursionError) as error:
        sys.exit(f"Tether Preview: {error}")
    except KeyboardInterrupt:
        pass


if __name__ == "__main__":
    main()
