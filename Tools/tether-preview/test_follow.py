"""How an edit gets from the runner to the running app, without a browser, port or compiler."""

import json
import threading
import time
import unittest
from unittest.mock import Mock, patch

import follow
import render

BUILD, NEXT = "a" * 64, "b" * 64
TAB = "1" * 32
FRAME = dict(action="frame", width=951, height=669, build=BUILD, screen=TAB, tab=TAB)
SETTINGS = dict(FRAME, action="settings", appearance="dark", reduceMotion=False, contrast=False)


def answer(version, *modules, build=BUILD, status="ready", message=""):
    return dict(version=version, build=build, status=status, message=message,
                modules=[dict(path=f"/modules/{n}", isWhole=whole, forget=[]) for n, whole in modules])


class FollowerTests(unittest.TestCase):
    def setUp(self):
        self.answers = []
        self.screens, self.install = Mock(), Mock()
        self.load = Mock(return_value=(b"page", b"notices"))
        self.follower = follow.Follower(self.read, self.load, self.screens, self.install)
        self.follower.build = BUILD

    def read(self, path, _):
        return json.dumps(self.answers.pop(0)).encode() if path.startswith("/changes") else path.encode()

    def step(self, item):
        self.answers.append(item)
        self.follower.step()

    def test_an_open_app_gets_only_the_code_it_does_not_have(self):
        self.step(answer(1, (1, True)))
        self.step(answer(2, (1, True), (2, False)))
        every, new = self.screens.change.call_args.args
        self.assertEqual([m["isWhole"] for m in every], [True, False])
        self.assertEqual(new, every[1:])
        self.step(answer(3, (1, True), (2, False), status="failed", message="no"))
        self.assertEqual(self.screens.change.call_count, 2)
        self.assertEqual(self.follower.after(0), dict(version=3, status="failed", message="no"))
        self.assertIsNone(self.follower.after(3))

    def test_a_new_build_is_installed_before_the_screens_open_again(self):
        self.step(answer(1, (1, True)))
        order = Mock()
        order.attach_mock(self.install, "install")
        order.attach_mock(self.screens.restart, "restart")
        self.step(answer(2, build=NEXT))
        self.load.assert_called_once_with(NEXT)
        self.assertEqual([call[0] for call in order.mock_calls], ["install", "restart"])
        self.step(answer(3, (2, False), build=NEXT))
        self.assertEqual(len(self.screens.change.call_args.args[1]), 1)

    def test_a_stopped_app_names_the_build_it_ran(self):
        asked = threading.Event()
        self.follower.read = Mock(side_effect=lambda *_: asked.set())
        self.follower.stopped()
        self.assertTrue(asked.wait(5))
        self.follower.read.assert_called_once_with(f"/stopped?build={BUILD}", "application/json")

    def test_an_answer_that_is_not_the_runners_changes_nothing(self):
        for changes in (dict(status="other"), dict(version="1"), dict(message=1),
                        dict(modules=[dict(path="/simulator", isWhole=True, forget=[])]),
                        dict(modules=[dict(path="/modules/1/..", isWhole=True, forget=[])]),
                        dict(modules=[dict(path="/modules/1", isWhole=True, forget=[1])])):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.step(dict(answer(1), **changes))
        self.screens.change.assert_not_called()
        self.assertIsNone(self.follower.after(0))


class ScreensTests(unittest.TestCase):
    def setUp(self):
        self.host = object.__new__(render.Screens)
        self.host.build, self.host.kind, self.host.port, self.host.accessibility = BUILD, "swift", 3210, ""
        self.host.departed, self.host.settings, self.host.modules = {}, {}, []
        self.host.tab_lock, self.host.watches = threading.Lock(), threading.BoundedSemaphore(1)
        self.host.tasks = render.queue.Queue()
        self.host.follower = Mock()

    def dispatch(self, screen, *steps):
        """Run commands and changes in order, as the browser's thread does."""
        screen.side_effect = lambda *args: Mock(tab=TAB, touched=time.monotonic(), args=args)
        for step in steps:
            self.host.tasks.put((step, render.Future())) if isinstance(step, dict) else step()
        self.host.tasks.put(None)
        made = []
        make = screen.side_effect
        screen.side_effect = lambda *args: made.append(make(*args)) or made[-1]
        with patch("builtins.print"):
            self.host.dispatch(Mock())
        return made

    @patch("render.Screen")
    def test_a_screen_that_opens_after_an_edit_loads_all_of_it(self, screen):
        first, second = dict(code="1"), dict(code="2")
        made = self.dispatch(screen, FRAME, lambda: self.host.change([first], [first]),
                             lambda: self.host.change([first, second], [second]), dict(FRAME, screen="2" * 32))
        self.assertEqual([call.args[0] for call in made[0].load.call_args_list], [[], [first], [second]])
        self.assertEqual([call.kwargs["keep"] for call in made[0].load.call_args_list], [False, True, True])
        made[1].load.assert_called_once_with([first, second], keep=False)

    @patch("render.Screen")
    def test_an_app_that_cannot_take_code_stays_in_view_and_asks_for_a_new_build(self, screen):
        def make(*_):
            made = Mock(tab=TAB, touched=time.monotonic())
            made.load.side_effect = lambda modules, keep: modules and Mock(side_effect=render.TimeoutError)()
            return made

        screen.side_effect = make
        reply = render.Future()
        for item in ((dict(FRAME), render.Future()), None, (dict(FRAME), reply), None):
            if item is None:
                self.host.change([dict(code="1")], [dict(code="1")])
            else:
                self.host.tasks.put(item)
        self.host.tasks.put(None)
        with patch("builtins.print"):
            self.host.dispatch(Mock())
        self.assertEqual(screen.call_count, 2)
        self.assertIsNone(reply.exception())
        self.host.follower.stopped.assert_called_once_with()

    @patch("render.Screen")
    def test_a_restart_opens_the_app_again_with_its_settings(self, screen):
        made = self.dispatch(screen, FRAME, SETTINGS, self.host.restart, FRAME)
        made[0].context.close.assert_called_once()
        ran = [call.args[0] for call in made[1].run.call_args_list]
        self.assertEqual([command["action"] for command in ran], ["settings", "frame"])
        self.assertEqual(ran[0]["appearance"], "dark")

    def test_news_ends_the_wait_for_a_tab(self):
        news = dict(version=2, status="ready", message="")
        self.host.follower.after = lambda version: None if version == 2 else news
        watch = dict(action="watch", tab=TAB, build=BUILD)
        with patch("render.selectors.DefaultSelector"):
            self.assertEqual(self.host.watch(dict(watch, version=1), Mock()), news)
        self.assertEqual(self.host.departed, {})
        with self.assertRaises(ValueError):
            self.host.watch(dict(watch, version="1"), Mock())


if __name__ == "__main__":
    unittest.main()
