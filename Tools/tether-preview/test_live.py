"""Live input, resize and agent routing without a browser, port or device."""

import math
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
        for changes in (dict(width=4096), dict(height=True), dict(screen="another"),
                        dict(build="c" * 64), dict(action="unknown"), dict(action="key", key="Other"),
                        dict(action="tap", x=0, y=1.2), dict(action="tap", x=math.nan, y=0),
                        dict(action="pointer", phase="moved", x=False, y=0),
                        dict(action="settings", appearance="dark", contrast=True),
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
