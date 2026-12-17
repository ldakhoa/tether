"""The runner end to end against a fake MCP server that can be told to misbehave."""

import copy
import json
import os
import tempfile
import time
import unittest
from pathlib import Path

from automationbench import config as cfg
from automationbench.devices import FakeDevice
from automationbench.runner import Run, Server, aggregate

FAKE = str(Path(__file__).with_name("fake_server.py"))
APP = {"id": "fake", "platform": "ios", "bundle": "example.fake", "kind": "fixture", "held_out": False,
       "capabilities": ["now", "later"]}


class FileLogDevice(FakeDevice):
    """A device whose app log is the file the fake server writes."""

    def __init__(self, path):
        super().__init__()
        self.path = path

    def launch(self, app, arguments=(), **_):
        super().launch(app, arguments)
        with open(self.path, "a") as stream:
            stream.write(json.dumps({"event": "launch", "seq": 0, "t": time.monotonic_ns()}) + "\n")

    def read_log(self, app):
        try:
            return Path(self.path).read_text()
        except FileNotFoundError:
            return ""


def run_mode(mode, workloads, samples=3):
    with tempfile.TemporaryDirectory() as tmp:
        log = os.path.join(tmp, "bench.events")
        os.environ["FAKE_MODE"] = mode
        os.environ["FAKE_LOG"] = log
        device = FileLogDevice(log)
        apps, work = cfg.load()
        server = Server("fake", FAKE, device="fake")
        options = {"apps": [copy.deepcopy(APP)], "samples": samples, "blocks": 1, "warmup": 1,
                   "only": workloads, "group": None, "measure_app": False}
        run = Run(device, [server], apps, work, options, log=lambda *_: None)
        try:
            server.start()
            run.execute()
        finally:
            server.stop()
            os.environ.pop("FAKE_MODE", None)
            os.environ.pop("FAKE_LOG", None)
    return {row["workload"]: row for row in aggregate(run.results)}


class EngineTests(unittest.TestCase):
    def test_correct_server_passes_every_check(self):
        rows = run_mode("ok", ["tap_ref_fullui", "tap_id_verified", "tap_label_verified", "describe_ui_only",
                               "delayed_wait_for"], samples=3)
        self.assertEqual(len(rows), 5)
        for name, row in rows.items():
            self.assertEqual(row["n"], 3, name)
            self.assertEqual(row["success_rate"], 1.0, f"{name}: {row['evidence']}")
            self.assertEqual(sum(row["failed_samples"].values()), 0, name)
            self.assertGreater(row["all"]["p50"], 0)

    def test_stale_ui_is_counted_not_dropped(self):
        row = run_mode("stale", ["tap_ref_fullui"])["tap_ref_fullui"]
        self.assertEqual(row["n"], 3)
        self.assertEqual(row["success_rate"], 0.0)
        self.assertEqual(row["failed_samples"]["stale"], 3)
        self.assertEqual(len(row["all"] and row["samples_ms"]), 3)

    def test_duplicate_element(self):
        row = run_mode("duplicate", ["describe_ui_only"])["describe_ui_only"]
        self.assertEqual(row["failed_samples"]["duplicate"], 3)

    def test_missing_element(self):
        row = run_mode("missing", ["describe_ui_only"])["describe_ui_only"]
        self.assertEqual(row["failed_samples"]["missing"], 3)

    def test_tap_delivered_twice(self):
        row = run_mode("double_tap", ["tap_id_verified"])["tap_id_verified"]
        self.assertEqual(row["failed_samples"]["wrong_hit"], 3)
        self.assertEqual(row["success_rate"], 0.0)

    def test_tap_reaches_the_wrong_control(self):
        row = run_mode("wrong_hit", ["tap_id_verified"])["tap_id_verified"]
        self.assertEqual(row["failed_samples"]["wrong_hit"], 3)

    def test_claimed_tap_that_never_reached_the_app(self):
        row = run_mode("swallowed", ["tap_id_verified"])["tap_id_verified"]
        self.assertEqual(row["success_rate"], 0.0)
        self.assertTrue(row["failed_samples"]["wrong_hit"] or row["failed_samples"]["state"])

    def test_missing_refs(self):
        row = run_mode("no_refs", ["describe_ui_only"])["describe_ui_only"]
        self.assertEqual(row["failed_samples"]["refs"], 3)

    def test_shared_refs(self):
        row = run_mode("same_refs", ["describe_ui_only"])["describe_ui_only"]
        self.assertEqual(row["failed_samples"]["refs"], 3)

    def test_late_state_is_waited_for_by_the_log_settle(self):
        row = run_mode("late", ["delayed_wait_for"])["delayed_wait_for"]
        self.assertEqual(row["success_rate"], 1.0, row["evidence"])


if __name__ == "__main__":
    unittest.main()
