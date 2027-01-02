"""The Live browser's screen provider. Every screen is a disposable browser context.

Only the pinned app is loaded, with the original sandbox. The client can request a
display size and input on that app. It cannot navigate, evaluate code or capture
the user's desktop. Playwright and its browser live on a single worker thread.
"""

from concurrent.futures import Future, TimeoutError
import math
import json
import queue
import re
import selectors
import shutil
import sys
import threading
import time

# Upright point sizes from lib/frame.ts and the Duo's inner display.
DISPLAYS = {(402, 874), (874, 402), (820, 1180), (1180, 820), (951, 669), (466, 678)}
KEYS = {"Backspace", "Enter", "Escape", "Tab", "ArrowUp", "ArrowDown", "ArrowLeft",
        "ArrowRight", "Home", "End", "PageUp", "PageDown", "Delete", "Space"}
MAX_SCREENS = 8
IDLE_SECONDS = 30 * 60
RECONNECT_SECONDS = 10
WATCH_SECONDS = 20
NEWS_SECONDS = 0.1
NAVIGATION_MS = 90_000
FIRST_DISPLAY_MS = 30_000
ACTION_SECONDS = 20
STARTUP_SECONDS = (NAVIGATION_MS + FIRST_DISPLAY_MS) / 1000 + ACTION_SECONDS


def chord(value):
    """Translate Tether key sequences into keyboard events on this app alone."""
    if not isinstance(value, str) or len(value) > 48:
        raise ValueError("Invalid key sequence.")
    parts = value.lower().split("+")
    names = {key.lower(): key for key in KEYS}
    names.update({"return": "Enter", "esc": "Escape", "up": "ArrowUp", "down": "ArrowDown",
                  "left": "ArrowLeft", "right": "ArrowRight", "delete": "Backspace"})
    modifiers = {"shift": "Shift", "ctrl": "Control", "control": "Control",
                 "cmd": "ControlOrMeta", "command": "ControlOrMeta", "alt": "Alt", "option": "Alt"}
    key = parts.pop()
    if not (key in names or re.fullmatch("[a-z0-9]", key)) or not all(m in modifiers for m in parts):
        raise ValueError("Unsupported key sequence.")
    return "+".join([modifiers[m] for m in parts] + [names.get(key, key)])


def valid_id(value):
    return isinstance(value, str) and re.fullmatch(r"[0-9a-f]{32}", value) is not None


def validate(command, build, *, watch=False):
    if not isinstance(command, dict) or command.get("build") != build:
        raise ValueError("Unknown preview.")
    if (watch or "tab" in command) and not valid_id(command.get("tab")):
        raise ValueError("Invalid preview tab.")
    action = command.get("action")
    if watch:
        if action != "watch" or type(command.get("version", 0)) is not int:
            raise ValueError("Expected a tab watch.")
        return
    if not valid_id(command.get("screen")):
        raise ValueError("Unknown screen.")
    if action == "close":
        return
    size = command.get("width"), command.get("height")
    if not all(type(n) is int for n in size) or size not in DISPLAYS:
        raise ValueError("Unsupported display size.")
    if action in ("pointer", "tap", "code"):
        if ((action == "pointer" and command.get("phase") not in ("began", "moved", "ended", "cancelled"))
                or not all(type(n) in (float, int) and 0 <= n <= 1 and math.isfinite(n)
                           for n in (command.get("x"), command.get("y")))):
            raise ValueError("Invalid point.")
    elif action == "type":
        text = command.get("text")
        if not isinstance(text, str) or not 0 < len(text.encode("utf-8")) <= 16384:
            raise ValueError("Invalid text.")
    elif action == "key":
        if not isinstance(command.get("key"), str) or command["key"] not in KEYS:
            raise ValueError("Unsupported key.")
    elif action == "keys":
        sequence = command.get("sequence")
        if not isinstance(sequence, list) or not 1 <= len(sequence) <= 200:
            raise ValueError("Invalid key sequence.")
        for key in sequence:
            chord(key)
    elif action == "settings":
        if (command.get("appearance") not in ("light", "dark")
                or type(command.get("reduceMotion")) is not bool
                or type(command.get("contrast")) is not bool
                or not all(isinstance(command.get(name), str) and re.fullmatch(r"[A-Za-z0-9-]{0,60}", command[name])
                           for name in ("textSize", "language"))):
            raise ValueError("Invalid display preference.")
    elif action == "preview":
        if (not isinstance(command.get("id"), str) or len(command["id"]) > 500
                or type(command.get("line", 0)) is not int or not 0 <= command.get("line", 0) < 1 << 31):
            raise ValueError("Unknown preview.")
    elif action not in ("frame", "screenshot", "elements", "previews"):
        raise ValueError("Unknown screen command.")

def chosen(command):
    """The preview that a command names. Its line finds it once an edit has renamed it."""
    return {"id": command["id"], "line": command.get("line", 0)}


# Where a Swift viewer shows its app: Codex Cloud's puts it in a frame, swiftui/shell.html in the page.
SWIFT_SCREEN = "iframe:visible, #device > #app"


class Screen:
    def __init__(self, browser, kind, build, port, width, height, tab=None):
        self.tab = tab
        self.swift = kind == "swift"
        url = f"http://127.0.0.1:{port}/builds/{build}/simulator" + ("?device=window" if self.swift else "")
        self.touched = time.monotonic()
        self.context = browser.new_context(viewport={"width": width, "height": height},
                                           accept_downloads=False, service_workers="block")
        try:
            self.page = self.context.new_page()
            self.page.set_default_timeout(8000)

            def allow_app(route):
                request = route.request
                if (request.url == url and request.method == "GET"
                        and request.is_navigation_request() and request.frame == self.page.main_frame):
                    # Chromium can read our immutable, sandboxed response directly.
                    # Copying a SwiftUI viewer through the automation pipe can take
                    # longer than the whole app startup on a Cloud computer.
                    route.continue_()
                else:
                    route.abort()

            self.context.route("**/*", allow_app)
            response = self.page.goto(url, timeout=NAVIGATION_MS)
            if response is None or response.status != 200 or response.url != url:
                raise RuntimeError("Could not load the installed build.")
            self.pressed = False
            self.clip = None
            self.fit(width, height)
        except Exception:
            self.context.close()
            raise

    def fit(self, width, height):
        if self.clip and (self.clip["width"], self.clip["height"]) == (width, height):
            return
        if self.pressed:
            self.release()
        viewport = {"width": width, "height": height}
        if not self.swift:
            self.page.set_viewport_size(viewport)
            self.clip = dict(viewport, x=0, y=0)
            return
        # The Swift runner's Window mode fits its app into the space left by
        # its own controls. Measure that space on each resize. A changed viewer
        # must fail visibly instead of forwarding taps to the runner toolbar.
        screen = self.page.locator(SWIFT_SCREEN).first
        for _ in range(5):
            self.page.set_viewport_size(viewport)
            screen.wait_for(state="visible", timeout=FIRST_DISPLAY_MS if self.clip is None else 8000)
            self.page.evaluate("() => new Promise(done => requestAnimationFrame(() => requestAnimationFrame(done)))")
            box = screen.bounding_box()
            if not box:
                break
            dx, dy = width - round(box["width"]), height - round(box["height"])
            if not dx and not dy and box["x"] >= 0 and box["y"] >= 0:
                self.clip = dict(x=round(box["x"]), y=round(box["y"]), width=width, height=height)
                if self.clip["x"] + width <= viewport["width"] and self.clip["y"] + height <= viewport["height"]:
                    return
                break
            viewport = {"width": viewport["width"] + dx, "height": viewport["height"] + dy}
            if not (width <= viewport["width"] <= width + 320 and height <= viewport["height"] <= height + 320):
                break
        self.clip = None
        raise RuntimeError("The Swift viewer could not fit this display.")

    def release(self):
        # Move outside the app before cancelling a pointer to avoid clicking it.
        self.page.mouse.move(-1, -1)
        self.page.mouse.up()
        self.pressed = False

    def load(self, parts, preview=None, settings=None):
        """Start the app that these are the parts of, or one of its previews. An app that runs here
        takes them as edits."""
        if preview:
            self.page.evaluate("preview => window.tetherShow(preview)", preview)
        if settings:
            self.page.evaluate("look => window.tetherLook(look)", settings)
        self.page.evaluate("""([parts, limit]) => Promise.race([window.tetherHot(parts), new Promise(
            (_, reject) => setTimeout(reject, limit, new Error("The app did not start.")))])""",
                           [parts, FIRST_DISPLAY_MS])

    def run(self, command, accessibility):
        self.touched = time.monotonic()
        self.fit(command["width"], command["height"])
        action = command["action"]
        if action in ("pointer", "tap"):
            phase = "began" if action == "tap" else command["phase"]
            if phase == "cancelled":
                if self.pressed:
                    self.release()
            elif phase == "began" or self.pressed:
                if self.pressed and phase == "began":
                    self.release()
                x = min(self.clip["width"] - 1, command["x"] * self.clip["width"])
                y = min(self.clip["height"] - 1, command["y"] * self.clip["height"])
                self.page.mouse.move(self.clip["x"] + x, self.clip["y"] + y)
                if action == "tap":
                    self.page.mouse.click(self.clip["x"] + x, self.clip["y"] + y)
                elif phase == "began":
                    self.page.mouse.down()
                    self.pressed = True
                elif phase == "ended":
                    self.page.mouse.up()
                    self.pressed = False
        elif action == "type":
            self.page.keyboard.insert_text(command["text"])
        elif action == "key":
            self.page.keyboard.press(command["key"])
        elif action == "keys":
            for key in command["sequence"]:
                self.page.keyboard.press(chord(key))
        elif action == "settings":
            self.page.emulate_media(color_scheme=command["appearance"],
                                    reduced_motion="reduce" if command["reduceMotion"] else "no-preference",
                                    contrast="more" if command["contrast"] else "no-preference")
            self.page.evaluate("look => window.tetherLook?.(look)", command)
        elif action == "preview":
            self.page.evaluate("preview => window.tetherShow(preview)", chosen(command))
        elif action == "previews":
            return self.page.evaluate("() => window.tetherPreviews()").encode(), "application/json"
        elif action == "code":
            return self.page.evaluate("([x, y]) => window.tetherCode(x, y)", [
                command["x"] * self.clip["width"], command["y"] * self.clip["height"]]).encode(), "application/json"
        elif action == "elements":
            if not self.swift:
                result = self.page.locator("body").evaluate(accessibility)
            elif self.page.locator("iframe:visible").count():
                result = self.page.frame_locator("iframe:visible").first.locator("body").evaluate(accessibility)
            else:
                # The app is in the viewer's own page, below its controls.
                result = self.page.locator("#app").evaluate(accessibility)
                result["screen"] = dict(width=self.clip["width"], height=self.clip["height"])
                for element in result["elements"]:
                    element["frame"]["x"] -= self.clip["x"]
                    element["frame"]["y"] -= self.clip["y"]
                result = self.page.evaluate("found => window.tetherElements?.(found) ?? found", result)
            return json.dumps(result).encode(), "application/json"
        elif action == "frame":
            return self.page.screenshot(type="jpeg", quality=94, clip=self.clip), "image/jpeg"
        elif action == "screenshot":
            return self.page.screenshot(type="png", clip=self.clip), "image/png"
        return b"", "text/plain"


class Screens:
    def __init__(self, kind, build, port, accessibility):
        self.kind = kind
        self.build = build
        self.port = port
        self.accessibility = accessibility
        # Set while the app's source is followed: what a screen that opens has to load, and the
        # settings of each open one, for when it has to open again.
        self.follower = None
        self.parts = []
        self.settings = {}
        self.previews = {}
        self.departed = {}
        self.tab_lock = threading.Lock()
        # Keep HTTP connections available for frames and input even when
        # several tabs for this origin share one browser connection pool.
        self.watches = threading.BoundedSemaphore(3)
        self.tasks = queue.Queue(32)
        self.ready = Future()
        self.worker = threading.Thread(target=self.serve, daemon=True)
        self.worker.start()
        self.ready.result(timeout=30)

    def watch(self, command, connection):
        """Wait for a loopback browser to disconnect, even if pagehide never ran.

        Returns whether it waited or, while the source is followed, news that the page does not
        have yet.
        """
        validate(command, self.build, watch=True)
        tab = command["tab"]
        with self.tab_lock:
            self.departed.pop(tab, None)
        # A normal timeout renews the watch. Only an actual disconnect marks
        # this tab, and the next watch or display request cancels that mark.
        if not self.watches.acquire(blocking=False):
            return False
        try:
            with selectors.DefaultSelector() as selector:
                selector.register(connection, selectors.EVENT_READ)
                until = time.monotonic() + WATCH_SECONDS
                while (left := until - time.monotonic()) > 0:
                    if self.follower and (news := self.follower.after(command.get("version", 0))):
                        return news
                    if selector.select(timeout=min(left, NEWS_SECONDS) if self.follower else left):
                        with self.tab_lock:
                            self.departed[tab] = time.monotonic()
                            if len(self.departed) > MAX_SCREENS * 4:
                                self.departed.pop(next(iter(self.departed)))
                        break
                    if not self.follower:
                        break
            return True
        finally:
            self.watches.release()

    def reclaim(self, screens):
        if len(screens) < MAX_SCREENS:
            return
        with self.tab_lock:
            cutoff = time.monotonic() - RECONNECT_SECONDS
            unused = ((screen.touched, key) for key, screen in screens.items()
                      if self.departed.get(screen.tab, math.inf) < cutoff and screen.touched < cutoff)
            _, key = min(unused, default=(None, None))
        if key is not None:
            screens.pop(key).context.close()

    def serve(self):
        try:
            from playwright.sync_api import sync_playwright
            with sync_playwright() as playwright:
                options = {}
                if sys.platform == "darwin":
                    options.update(channel="chrome", chromium_sandbox=True)
                elif shutil.which("chromium"):
                    options.update(executable_path=shutil.which("chromium"))
                browser = playwright.chromium.launch(**options)
                try:
                    self.ready.set_result(True)
                    self.dispatch(browser)
                finally:
                    browser.close()
        except Exception as error:
            if not self.ready.done():
                self.ready.set_exception(ValueError(
                    "Live needs Python Playwright and Chromium. Check the browser installation."
                ))
            else:
                print(f"Screen provider stopped ({type(error).__name__}).", file=sys.stderr)

    def dispatch(self, browser):
        screens = {}
        while True:
            for key, screen in list(screens.items()):
                if time.monotonic() - screen.touched > IDLE_SECONDS:
                    screens.pop(key).context.close()
            try:
                item = self.tasks.get(timeout=30)
            except queue.Empty:
                continue
            if item is None:
                return
            if callable(item):
                item(screens)
                continue
            command, result = item
            if not result.set_running_or_notify_cancel():
                continue
            key = command["screen"]
            try:
                tab = command.get("tab")
                if key in screens and screens[key].tab != tab:
                    raise ValueError("Choose a screen in this tab.")
                if command["action"] == "close":
                    self.settings.pop(key, None)
                    self.previews.pop(key, None)
                    if key in screens:
                        screens.pop(key).context.close()
                    result.set_result((b"", "text/plain"))
                    continue
                if command["action"] == "preview":
                    self.previews[key] = chosen(command)
                if self.follower and command["action"] == "settings":
                    self.settings[key] = {name: command[name] for name in
                                          ("action", "appearance", "reduceMotion", "contrast", "textSize", "language")}
                if key not in screens:
                    self.open(browser, screens, key, command)
                try:
                    answer = screens[key].run(command, self.accessibility)
                except Exception:
                    if command["action"] not in ("preview", "settings") or not self.parts:
                        raise
                    # An app that has stopped, or that only runs as its page opens, is opened again for it.
                    screens.pop(key).context.close()
                    self.open(browser, screens, key, command)
                    try:
                        answer = screens[key].run(command, self.accessibility)
                    except Exception:
                        # It stops as it opens. Its settings are kept for when it does not.
                        if command["action"] != "settings":
                            raise
                        answer = b"", "text/plain"
                result.set_result(answer)
            except Exception as error:
                # Don't send Playwright errors (which may include app content)
                # to the client and don't log request data.
                print(f"Screen action failed ({type(error).__name__}).", file=sys.stderr, flush=True)
                result.set_exception(RuntimeError("Could not render this app."))

    def open(self, browser, screens, key, command):
        self.reclaim(screens)
        if len(screens) >= MAX_SCREENS:
            raise RuntimeError("Close another simulator to free a display.")
        screens[key] = Screen(browser, self.kind, self.build, self.port, command["width"], command["height"], command.get("tab"))
        if self.parts:
            try:
                screens[key].load(self.parts, self.previews.get(key), self.settings.get(key))
            except Exception as error:
                # It stops as it opens. The page says so until the next edit.
                print(f"The app stopped ({type(error).__name__}).", file=sys.stderr, flush=True)
        if key in self.settings and command["action"] != "settings":
            screens[key].run(dict(command, **self.settings[key]), self.accessibility)

    def change(self, parts, new):
        """Load `new` into every open app. One that opens later loads all of `parts`."""
        def load(screens):
            self.parts = parts
            for key, screen in list(screens.items()):
                try:
                    screen.load(new)
                except Exception as error:
                    # The next frame opens it again, with the current code.
                    print(f"Restarting a screen ({type(error).__name__}).", file=sys.stderr, flush=True)
                    screens.pop(key).context.close()
        self.tasks.put(load)

    def restart(self, parts):
        """Close every app. The next frame opens it again from `parts`."""
        def close(screens):
            self.parts = parts
            while screens:
                screens.popitem()[1].context.close()
        self.tasks.put(close)

    def request(self, command):
        validate(command, self.build)
        if "tab" in command:
            with self.tab_lock:
                self.departed.pop(command["tab"], None)
        result = Future()
        try:
            self.tasks.put_nowait((command, result))
            # A new context starts with its media settings or its first frame.
            # Don't extend the lifetime of a queued tap or key during startup.
            startup = command["action"] in ("settings", "frame", "preview")
            return result.result(timeout=STARTUP_SECONDS if startup else ACTION_SECONDS)
        except (queue.Full, TimeoutError) as error:
            result.cancel()
            raise RuntimeError("Screen busy.") from error

    def close(self):
        self.tasks.put(None, timeout=5)
        self.worker.join(timeout=10)
