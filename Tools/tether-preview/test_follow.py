"""How an edit gets from the runner to the running app, without a browser, port or compiler."""

import json
import threading
import time
import unittest
from unittest.mock import Mock, patch

import follow
import render

BUILD = "a" * 64
TAB = "1" * 32
FRAME = dict(action="frame", width=951, height=669, build=BUILD, screen=TAB, tab=TAB)
LOOK = dict(action="settings", appearance="dark", reduceMotion=False, contrast=False, textSize="accessibility-large", language="ar")
SETTINGS = dict(FRAME, **LOOK)


def answer(version, *parts, starts=1, status="ready", message=""):
    return dict(version=version, build=BUILD, status=status, message=message, starts=starts,
                parts=[dict(path=f"/parts/{n}", kind=kind, forget=[]) for n, kind in parts])


class FollowerTests(unittest.TestCase):
    def setUp(self):
        self.answers = []
        self.screens = Mock()
        self.follower = follow.Follower(self.read, self.screens)

    def read(self, path, _):
        return json.dumps(self.answers.pop(0)).encode() if path.startswith("/changes") else path.encode()

    def step(self, item):
        self.answers.append(item)
        self.follower.step()

    def test_an_open_app_gets_only_the_parts_it_does_not_have(self):
        self.step(answer(1, (1, "assets"), (2, "app")))
        self.assertEqual([part["kind"] for part in self.screens.restart.call_args.args[0]], ["assets", "app"])
        self.step(answer(2, (1, "assets"), (2, "app"), (3, "edit")))
        every, new = self.screens.change.call_args.args
        self.assertEqual([part["kind"] for part in every], ["assets", "app", "edit"])
        self.assertEqual(new, every[2:])
        self.assertEqual(new[0]["code"], "L3BhcnRzLzM=")  # /parts/3
        self.step(answer(3, (1, "assets"), (2, "app"), (3, "edit"), status="failed", message="no"))
        self.assertEqual(self.screens.change.call_count, 1)
        self.assertEqual(self.follower.after(0), dict(version=3, status="failed", message="no"))
        self.assertIsNone(self.follower.after(3))

    def test_an_app_that_has_to_open_again_does_so_on_every_screen(self):
        self.step(answer(1, (1, "app")))
        self.step(answer(2, (2, "app"), starts=2))
        self.assertEqual(self.screens.restart.call_count, 2)
        self.assertEqual(len(self.screens.restart.call_args.args[0]), 1)
        self.screens.change.assert_not_called()

    def test_a_visitors_browser_asks_for_what_the_app_is_made_of(self):
        self.follower.screens = None
        with patch("follow.WAIT_SECONDS", 0):
            self.assertEqual(self.follower.edits(0), dict(version=0, status="ready", message="", server=self.follower.id,
                                                          starts=0, parts=[]))
        self.step(answer(7, (4, "app"), starts=2))
        news = dict(version=1, status="ready", message="", server=self.follower.id, starts=2,
                    parts=[dict(path="/parts/4", kind="app", forget=[])])
        self.assertEqual(self.follower.edits(0), news)
        # A tab that was open before this server started may know the same version of another app.
        with patch("follow.WAIT_SECONDS", 60):
            self.assertEqual(self.follower.edits(1, "0" * 16), news)

    def test_an_answer_that_is_not_the_runners_changes_nothing(self):
        for changes in (dict(status="other"), dict(version="1"), dict(message=1), dict(starts=None),
                        dict(parts=[dict(path="/simulator", kind="app", forget=[])]),
                        dict(parts=[dict(path="/parts/1/..", kind="app", forget=[])]),
                        dict(parts=[dict(path="/parts/1", kind="page", forget=[])]),
                        dict(parts=[dict(path="/parts/1", kind="app", forget=[1])])):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.step(dict(answer(1), **changes))
        self.assertEqual(self.screens.mock_calls, [])
        self.assertIsNone(self.follower.after(0))


class ScreensTests(unittest.TestCase):
    def setUp(self):
        self.host = object.__new__(render.Screens)
        self.host.build, self.host.kind, self.host.port, self.host.accessibility = BUILD, "swift", 3210, ""
        self.host.departed, self.host.settings, self.host.previews, self.host.parts = {}, {}, {}, []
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
        made = self.dispatch(screen, lambda: self.host.restart([first]), FRAME,
                             lambda: self.host.change([first, second], [second]), dict(FRAME, screen="2" * 32))
        self.assertEqual([call.args[0] for call in made[0].load.call_args_list], [[first], [second]])
        made[1].load.assert_called_once_with([first, second], None, None)

    @patch("render.Screen")
    def test_a_preview_is_shown_again_when_the_app_opens_again(self, screen):
        show = dict(FRAME, action="preview", id="Home.swift/Dark", line=7)
        made = self.dispatch(screen, lambda: self.host.restart([dict(code="1")]), show, lambda: self.host.restart([dict(code="2")]), FRAME)
        self.assertEqual([item.load.call_args.args[1] for item in made], [dict(id="Home.swift/Dark", line=7)] * 2)

    @patch("render.Screen")
    def test_an_app_that_cannot_change_to_a_preview_is_opened_with_it(self, screen):
        show = dict(FRAME, action="preview", id="Home.swift")

        def opened(*args):
            made.append(Mock(tab=TAB, touched=time.monotonic(), args=args))
            made[0].run.side_effect = [(b"", "text/plain"), RuntimeError("The app stopped.")]
            return made[-1]

        made, screen.side_effect = [], opened
        result = render.Future()
        self.host.tasks.put(lambda _: self.host.parts.append(dict(code="1")))
        self.host.tasks.put((FRAME, render.Future()))
        self.host.tasks.put((show, result))
        self.host.tasks.put(None)
        self.host.dispatch(Mock())
        self.assertEqual([item.load.call_args.args[1] for item in made], [None, dict(id="Home.swift", line=0)])
        made[0].context.close.assert_called_once()
        self.assertEqual(result.result(0), made[1].run.return_value)

    @patch("render.Screen")
    def test_an_app_that_stops_as_it_opens_stays_in_view_until_the_next_edit(self, screen):
        bad, fix = dict(code="1"), dict(code="2")

        def make(*_):
            made = Mock(tab=TAB, touched=time.monotonic())
            made.load.side_effect = lambda parts: fix in parts or Mock(side_effect=render.TimeoutError)()
            return made

        screen.side_effect = make
        replies = [render.Future(), render.Future()]
        self.host.restart([bad])
        self.host.tasks.put((dict(FRAME), replies[0]))
        # The page stopped, so it takes no edit either. It opens again with all of them.
        self.host.change([bad, fix], [dict(code="2 for a page that stopped")])
        self.host.tasks.put((dict(FRAME), replies[1]))
        self.host.tasks.put(None)
        with patch("builtins.print"):
            self.host.dispatch(Mock())
        self.assertEqual(screen.call_count, 2)
        self.assertEqual([reply.exception() for reply in replies], [None, None])

    @patch("render.Screen")
    def test_an_app_whose_language_cannot_change_is_opened_again_with_it(self, screen):
        def opened(*_):
            made.append(Mock(tab=TAB, touched=time.monotonic()))
            made[0].run.side_effect = [(b"", "text/plain"), RuntimeError("Open the app again.")]
            if len(made) == 3:
                made[2].run.side_effect = RuntimeError("The app stopped.")
            return made[-1]

        made, screen.side_effect = [], opened
        results = [render.Future() for _ in range(3)]
        self.host.tasks.put(lambda _: self.host.parts.append(dict(code="1")))
        self.host.tasks.put((FRAME, results[0]))
        self.host.tasks.put((SETTINGS, results[1]))
        self.host.tasks.put(lambda _: setattr(made[1].run, "side_effect", RuntimeError("The app stopped.")))
        # It stops in this language, so the settings wait for the edit that fixes it.
        self.host.tasks.put((SETTINGS, results[2]))
        self.host.tasks.put(None)
        self.host.dispatch(Mock())
        self.assertEqual([item.load.call_args.args[2] for item in made], [None, LOOK, LOOK])
        self.assertEqual(results[1].result(0), made[1].run.return_value)
        self.assertEqual(results[2].result(0), (b"", "text/plain"))

    @patch("render.Screen")
    def test_a_restart_opens_the_app_again_with_its_settings(self, screen):
        made = self.dispatch(screen, FRAME, SETTINGS, lambda: self.host.restart([]), FRAME)
        made[0].context.close.assert_called_once()
        ran = [call.args[0] for call in made[1].run.call_args_list]
        self.assertEqual([command["action"] for command in ran], ["settings", "frame"])
        self.assertEqual({name: ran[0][name] for name in LOOK}, LOOK)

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
