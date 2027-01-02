"""Live input, resize and agent routing without a browser, port or device."""

import json
import math
import queue
import socket
import threading
import time
import unittest
from unittest.mock import Mock, patch

import agent
import render

BUILD = "a" * 64
TAB = "1" * 32
OTHER = "2" * 32
FRAME = dict(action="frame", width=951, height=669, build=BUILD, screen=TAB)
LOOK = dict(action="settings", appearance="dark", reduceMotion=False, contrast=True, textSize="large", language="zh-Hans")


class DisplayTests(unittest.TestCase):
    def test_the_only_navigation_is_the_pinned_build_on_tethers_own_listener(self):
        url = f"http://127.0.0.1:3210/builds/{BUILD}/simulator?device=window"
        browser = Mock()
        context = browser.new_context.return_value
        page = context.new_page.return_value
        page.goto.return_value.status = 200
        page.goto.return_value.url = url
        page.locator.return_value.first.bounding_box.side_effect = [
            dict(x=0, y=0, width=951, height=597), dict(x=0, y=0, width=951, height=669),
        ]
        render.Screen(browser, "swift", BUILD, 3210, 951, 669)
        page.goto.assert_called_once_with(url, timeout=render.NAVIGATION_MS)
        self.assertGreater(render.NAVIGATION_MS, 43_000)
        self.assertGreater(render.STARTUP_SECONDS * 1000, render.NAVIGATION_MS + render.FIRST_DISPLAY_MS)
        guard = context.route.call_args.args[1]
        for location, method, is_main, navigation in [
            (url, "GET", True, True), (url, "POST", True, True),
            (url, "GET", False, True), (url, "GET", True, False),
            (url.replace(BUILD, "b" * 64), "GET", True, True),
            ("http://127.0.0.1:3210/preview.json", "GET", True, True),
            ("https://example.com/", "GET", True, True),
        ]:
            route = Mock()
            route.request.url, route.request.method = location, method
            route.request.frame = page.main_frame if is_main else Mock()
            route.request.is_navigation_request.return_value = navigation
            guard(route)
            allowed = location == url and method == "GET" and is_main and navigation
            self.assertEqual(route.continue_.call_count, int(allowed))
            self.assertEqual(route.abort.call_count, int(not allowed))
            route.fulfill.assert_not_called()

    def test_elements_of_an_app_in_the_viewers_own_page_are_measured_from_its_display(self):
        screen = object.__new__(render.Screen)
        screen.swift, screen.pressed, screen.page = True, False, Mock()
        screen.clip = dict(x=0, y=40, width=951, height=669)
        frames, app = Mock(), Mock()
        frames.count.return_value = 0
        app.evaluate.return_value = dict(screen=dict(width=951, height=709), omitted=0,
                                         elements=[dict(frame=dict(x=10, y=50, width=20, height=20))])
        screen.page.locator.side_effect = lambda where: app if where == "#app" else frames
        # The page adds each element's place in the source.
        screen.page.evaluate.side_effect = lambda _, found: dict(found, elements=[
            dict(element, code=f"Row.swift:{element['frame']['y']}") for element in found["elements"]])
        body, _ = screen.run(dict(FRAME, action="elements"), "script")
        result = json.loads(body)
        self.assertEqual(result["screen"], dict(width=951, height=669))
        self.assertEqual(result["elements"], [dict(frame=dict(x=10, y=10, width=20, height=20), code="Row.swift:10")])

        screen.page.evaluate.side_effect = lambda _, point: json.dumps(point)
        self.assertEqual(screen.run(dict(FRAME, action="code", x=0.5, y=1), "script"), (b"[475.5, 669]", "application/json"))

    def test_unavailable_build_closes_context_before_touching_the_app(self):
        browser = Mock()
        context = browser.new_context.return_value
        page = context.new_page.return_value
        page.goto.return_value.status = 404
        with self.assertRaisesRegex(RuntimeError, "installed build"):
            render.Screen(browser, "swift", BUILD, 3210, 951, 669)
        context.close.assert_called_once()
        page.mouse.click.assert_not_called()

    @patch("render.Future")
    def test_only_starting_a_display_gets_the_longer_wait(self, future):
        screens = object.__new__(render.Screens)
        screens.tasks, screens.build = Mock(), BUILD
        screens.request(FRAME)
        future.return_value.result.assert_called_with(timeout=render.STARTUP_SECONDS)
        screens.request(dict(FRAME, action="tap", x=0.5, y=0.5))
        future.return_value.result.assert_called_with(timeout=render.ACTION_SECONDS)

    def test_app_inputs_are_tied_to_the_selected_build_and_an_upright_display(self):
        for width, height in render.DISPLAYS:
            render.validate(dict(FRAME, width=width, height=height), BUILD)
        for phase in ("began", "moved", "ended", "cancelled"):
            render.validate(dict(FRAME, action="pointer", x=0, y=1, phase=phase), BUILD)
        render.validate(dict(action="close", screen=TAB, build=BUILD), BUILD)
        render.validate(dict(FRAME, **LOOK), BUILD)
        render.validate(dict(FRAME, action="code", x=0.5, y=0.5), BUILD)
        for changes in (dict(width=4096), dict(height=True), dict(screen="another"),
                        dict(build="c" * 64), dict(action="unknown"), dict(action="key", key="Other"),
                        dict(action="tap", x=0, y=1.2), dict(action="tap", x=math.nan, y=0), dict(action="code", x=2, y=0),
                        dict(action="pointer", phase="moved", x=False, y=0),
                        dict(LOOK, reduceMotion=None), dict(LOOK, textSize=None), dict(LOOK, language="ar'); --"),
                        dict(action="keys", sequence=["control+"]), dict(action="type", text="")):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                render.validate(dict(FRAME, **changes), BUILD)

    def test_window_mode_measures_the_app_and_never_taps_the_viewer_toolbar(self):
        screen = object.__new__(render.Screen)
        screen.swift, screen.pressed, screen.clip = True, False, None
        screen.page = Mock()
        viewer = screen.page.locator.return_value.first
        viewer.bounding_box.side_effect = [
            dict(x=0, y=42, width=951, height=597), dict(x=0, y=42, width=951, height=669),
            dict(x=0, y=46, width=466, height=612), dict(x=0, y=46, width=466, height=678),
            dict(x=0, y=0, width=1, height=1),
        ]
        screen.run(dict(FRAME, action="tap", x=0, y=0), "")
        screen.page.mouse.click.assert_called_once_with(0, 42)
        screen.run(dict(FRAME, width=466, height=678, action="tap", x=1, y=1), "")
        screen.page.mouse.click.assert_called_with(465, 723)
        screen.page.set_viewport_size.assert_called_with({"width": 466, "height": 744})
        screen.page.goto.assert_not_called()
        with self.assertRaises(RuntimeError):
            screen.run(dict(FRAME, action="tap", x=1, y=1), "")
        self.assertIsNone(screen.clip)
        self.assertEqual(screen.page.mouse.click.call_count, 2)


class BrowserTabTests(unittest.TestCase):
    def setUp(self):
        self.host = object.__new__(render.Screens)
        self.host.build = BUILD
        self.host.departed, self.host.parts, self.host.settings = {}, [], {}
        self.host.follower = None
        self.host.tab_lock = threading.Lock()
        self.host.watches = threading.BoundedSemaphore(1)
        self.watch = dict(action="watch", tab=TAB, build=BUILD)

    def test_watch_is_scoped_to_the_current_tab_and_build(self):
        for changes in (dict(tab=None), dict(tab=""), dict(tab="third"), dict(tab=12),
                        dict(action="frame"), dict(build="b" * 64)):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.host.watch(dict(self.watch, **changes), None)
        with self.assertRaises(ValueError):
            render.validate(dict(FRAME, tab=""), BUILD)
        with self.assertRaises(ValueError):
            render.validate(self.watch, BUILD)
        self.assertEqual(self.host.departed, {})

    def test_quit_without_pagehide_is_detected_and_renewal_cancels_it(self):
        connection, peer = socket.socketpair()
        with connection:
            peer.close()
            self.assertTrue(self.host.watch(self.watch, connection))
        self.assertIn(TAB, self.host.departed)
        with patch("render.selectors.DefaultSelector") as selector:
            selector.return_value.__enter__.return_value.select.return_value = []
            self.assertTrue(self.host.watch(self.watch, Mock()))
            self.assertNotIn(TAB, self.host.departed)
            with self.host.watches:
                self.assertFalse(self.host.watch(self.watch, Mock()))
            selector.assert_called_once()

    def test_only_a_full_server_reclaims_one_idle_disconnected_screen_after_grace(self):
        old = time.monotonic() - render.RECONNECT_SECONDS - 1
        first = Mock(tab=TAB, touched=old - 1)
        second = Mock(tab=TAB, touched=old)
        screens = {i: Mock(tab=OTHER, touched=old - 2) for i in range(render.MAX_SCREENS - 2)}
        screens["first"] = first
        self.host.departed[TAB] = old
        self.host.reclaim(screens)
        self.assertIn("first", screens)
        screens["second"] = second
        self.host.departed[TAB] = time.monotonic()
        self.host.reclaim(screens)
        self.assertEqual(len(screens), render.MAX_SCREENS)
        self.host.departed[TAB] = old
        self.host.reclaim(screens)
        first.context.close.assert_called_once()
        self.assertNotIn("first", screens)
        self.assertEqual(len(screens), render.MAX_SCREENS - 1)
        for screen in screens.values():
            screen.context.close.assert_not_called()

    @patch("render.Screen")
    def test_a_second_tab_cannot_close_or_control_an_existing_screen(self, screen):
        self.host.tasks = queue.Queue()
        self.host.kind, self.host.port, self.host.accessibility = "swift", 3210, ""
        screen.return_value.tab = TAB
        screen.return_value.touched = time.monotonic()
        replies = []
        for action, tab in (("frame", TAB), ("frame", OTHER), ("close", OTHER), ("frame", TAB)):
            replies.append(render.Future())
            self.host.tasks.put((dict(FRAME, action=action, tab=tab), replies[-1]))
        self.host.tasks.put(None)
        with patch("builtins.print"):
            self.host.dispatch(Mock())
        self.assertIsNone(replies[0].exception())
        self.assertIsInstance(replies[1].exception(), RuntimeError)
        self.assertIsInstance(replies[2].exception(), RuntimeError)
        self.assertIsNone(replies[3].exception())
        screen.assert_called_once()
        self.assertEqual(screen.return_value.run.call_count, 2)
        screen.return_value.context.close.assert_not_called()


class AgentTests(unittest.TestCase):
    def setUp(self):
        self.peer = object.__new__(agent.Agent)
        self.peer.condition = threading.Condition()
        self.peer.connected = 1
        self.peer.client = TAB
        self.peer.last_poll = time.monotonic()
        self.peer.pending = None

    def test_mcp_methods_only_offer_preview_actions(self):
        self.assertTrue(agent.valid_arguments("tap", {"device": "initial", "x": 0, "y": 15.5}))
        self.assertTrue(agent.valid_arguments("set_device_setting", {"setting": "posture", "value": "closed"}))
        for name, args in (("tap", {"x": True}), ("tap", {"y": math.inf}), ("tap", {"unknown": 1}),
                           ("screenshot", {"format": "other"}), ("set_device_setting", {"value": "open"}),
                           ("set_device_setting", {"setting": "other", "value": True}), ("run", {})):
            with self.subTest(name=name, args=args):
                self.assertFalse(agent.valid_arguments(name, args))
        self.peer.last_poll -= 5
        self.assertTrue(self.peer.call({"name": "list_devices"})["isError"])
        self.assertIsNone(self.peer.pending)

    def test_new_tab_gets_toolbar_status_before_long_polling(self):
        self.peer.client = None
        with patch.object(self.peer.condition, "wait") as wait:
            poll = {"action": "poll", "client": TAB}
            self.assertEqual(self.peer.exchange(poll), {"available": True, "agents": 1})
            wait.assert_not_called()
            self.assertFalse(self.peer.exchange(dict(poll, client=OTHER))["available"])
            self.peer.exchange(poll)
            wait.assert_called_once_with(timeout=1)

    def test_only_an_idle_owner_can_release_the_channel_for_a_reload(self):
        self.peer.exchange({"action": "leave", "client": OTHER})
        self.assertFalse(self.peer.exchange({"action": "poll", "client": OTHER})["available"])
        self.peer.pending = {"client": TAB, "id": "1", "sent": True}
        self.peer.exchange({"action": "leave", "client": TAB})
        self.assertFalse(self.peer.exchange({"action": "poll", "client": OTHER})["available"])
        self.peer.pending = None
        self.peer.exchange({"action": "leave", "client": TAB})
        self.assertTrue(self.peer.exchange({"action": "poll", "client": OTHER})["available"])
        self.assertEqual(self.peer.client, OTHER)

    def test_only_the_active_tab_receives_an_action_and_answers_once(self):
        job = {"id": "1", "client": TAB, "tool": "tap", "args": {"label": "Save round"}}
        self.peer.pending = job
        self.assertFalse(self.peer.exchange({"action": "poll", "client": OTHER})["available"])
        reply = self.peer.exchange({"action": "poll", "client": TAB})
        self.assertEqual(reply["call"]["args"], job["args"])
        self.assertTrue(job["sent"])
        answer = {"action": "answer", "client": TAB, "id": "1", "result": {"content": []}}
        for invalid in (dict(answer, client=OTHER), dict(answer, id="2")):
            with self.assertRaises(ValueError):
                self.peer.exchange(invalid)
        self.assertNotIn("response", job)
        self.peer.exchange(answer)
        self.assertEqual(job["response"], answer["result"])
        with self.assertRaises(ValueError):
            self.peer.exchange(answer)
