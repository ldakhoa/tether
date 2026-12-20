import json
import os
import tempfile
import unittest
from pathlib import Path

from automationbench import eventlog, report, resources, servers, stats, trace, verify
from automationbench.engine import Context, DriverBackend, Outcome, verify_sample
from automationbench.verify import Failure, Selectors, check_log, check_ui, elements_of
from automationbench.webdriver import elements_from_source


class StatsTests(unittest.TestCase):
    def test_nearest_rank_percentiles(self):
        values = list(range(1, 21))  # 1..20
        self.assertEqual(stats.percentile(values, 0.95), 19)
        self.assertEqual(stats.percentile(values, 0.5), 10)
        self.assertEqual(stats.percentile([5], 0.95), 5)
        self.assertIsNone(stats.percentile([], 0.5))

    def test_summary(self):
        s = stats.summarize([10, 20, 30, 40])
        self.assertEqual((s["n"], s["p50"], s["p95"], s["min"], s["max"]), (4, 25, 40, 10, 40))
        self.assertAlmostEqual(s["mean"], 25)
        self.assertEqual(stats.summarize([])["n"], 0)

    def test_unsorted_input_is_not_modified(self):
        values = [3, 1, 2]
        stats.summarize(values)
        self.assertEqual(values, [3, 1, 2])

    def test_cputime(self):
        self.assertAlmostEqual(stats.parse_cputime("0:01.50"), 1.5)
        self.assertAlmostEqual(stats.parse_cputime("1:02:03.25"), 3723.25)
        self.assertEqual(stats.parse_cputime("1-00:00:00"), 86400)


class AndroidReaderTests(unittest.TestCase):
    def setUp(self):
        self.folder = tempfile.mkdtemp()
        self.daemon = Path(self.folder) / "tether-daemon"
        self.daemon.write_text("")
        self.saved = {k: os.environ.pop(k) for k in list(os.environ) if k.startswith("TETHER_ANDROID_")}

    def tearDown(self):
        os.environ.update(self.saved)

    def test_a_host_without_the_agent_file_reads_with_uiautomator(self):
        reader = servers.android_reader(str(self.daemon), {})
        self.assertTrue(servers.is_slow(reader), reader)
        self.assertIn("TetherAndroidAgent.dex", reader)
        (Path(self.folder) / "TetherAndroidAgent.dex").write_bytes(b"dex")
        self.assertEqual(servers.android_reader(str(self.daemon), {}), "agent")

    def test_the_environment_overrides_the_folder(self):
        (Path(self.folder) / "TetherAndroidAgent.dex").write_bytes(b"dex")
        self.assertTrue(servers.is_slow(servers.android_reader(str(self.daemon), {"TETHER_ANDROID_UI_READER": "0"})))
        missing = {"TETHER_ANDROID_AGENT_DEX": str(Path(self.folder) / "nothing.dex")}
        self.assertTrue(servers.is_slow(servers.android_reader(str(self.daemon), missing)))
        self.assertFalse(servers.is_slow(servers.android_reader(None, {})))

    def test_slow_rows_are_marked_in_the_table(self):
        row = {"app": "views", "workload": "tap", "server": "a", "n": 1, "all": {"p50": 1, "p95": 1, "mean": 1},
               "calls": 1, "success_rate": 1.0, "equivalent": None, "resources": {},
               "failed_samples": {k: 0 for k in ("stale", "missing", "refs", "duplicate", "exposed", "wrong_hit",
                                                 "state", "error")}}
        self.assertNotIn("!", report.table([dict(row, android_reader="agent")]))
        table = report.table([dict(row, android_reader="uiautomator (no TetherAndroidAgent.dex beside tether-daemon)")])
        self.assertIn("a!", table)
        self.assertIn("not read by the on-device Android reader", table)


class MeterTests(unittest.TestCase):
    def test_cpu_delta_and_peak(self):
        readings = iter([{"app": (10.0, 1000)}, {"app": (10.5, 4096)}, {"app": (11.0, 2048)}])
        last = [None]

        def read():
            try:
                last[0] = next(readings)
            except StopIteration:
                pass
            return last[0]

        meter = resources.Meter(read, interval=60)
        meter.start()
        result = meter.stop()
        self.assertAlmostEqual(result["app"]["cpu_s"], 0.5)  # start (10.0) to stop (10.5)
        self.assertAlmostEqual(result["app"]["peak_mb"], 4.0)

    def test_merge_adds_cpu_keeps_peak(self):
        merged = resources.merge([{"a": {"cpu_s": 1, "peak_mb": 5}}, {"a": {"cpu_s": 2, "peak_mb": 3}}])
        self.assertEqual(merged["a"], {"cpu_s": 3, "peak_mb": 5})

    def test_android_proc_stats(self):
        stat = "123 (app process) S 1 2 3 4 5 6 7 8 9 10 250 150 0 0 20 0 1 0 100"
        out = resources.android_proc_stats(lambda cmd: stat if cmd.endswith("/stat") else "VmHWM:\t  2048 kB\n", 123)
        self.assertEqual(out, (4.0, 2048))


class TraceTests(unittest.TestCase):
    LINES = [
        {"stage": "mcp_transport", "start_ns": 0, "end_ns": 2_000_000, "detail": {"tool": "tap"}},
        {"stage": "accessibility_traversal", "start_ns": 2_000_000, "end_ns": 52_000_000, "detail": {}},
        {"stage": "accessibility_traversal", "start_ns": 60_000_000, "end_ns": 80_000_000, "detail": {}},
        {"stage": "hit_testing", "start_ns": 80_000_000, "end_ns": 81_000_000, "detail": {}},
        {"stage": "custom_stage", "start_ns": 5, "end_ns": 6_000_005, "detail": {}},
    ]

    def test_summary_orders_known_stages_first(self):
        text = "\n".join(json.dumps(l) for l in self.LINES) + "\n"
        spans, bad = trace.parse_spans(text)
        self.assertEqual(bad, [])
        summary = trace.summarize_spans(spans)
        self.assertEqual(list(summary), ["mcp_transport", "accessibility_traversal", "hit_testing", "custom_stage"])
        walk = summary["accessibility_traversal"]
        self.assertEqual(walk["n"], 2)
        self.assertAlmostEqual(walk["p50"], 35.0)
        self.assertAlmostEqual(walk["p95"], 50.0)
        self.assertAlmostEqual(walk["total_ms"], 70.0)

    def test_bad_lines_are_reported_not_dropped_silently(self):
        text = "\n".join([
            json.dumps(self.LINES[0]), "not json", json.dumps({"stage": "x", "start_ns": 5, "end_ns": 1}),
            json.dumps({"stage": "x"}), json.dumps({"stage": "x", "start_ns": True, "end_ns": 2}),
        ])
        spans, bad = trace.parse_spans(text)
        self.assertEqual(len(spans), 1)
        self.assertEqual(bad, [2, 3, 4, 5])

    def test_incremental_read_waits_for_complete_lines(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp, "t.trace")
            first = json.dumps(self.LINES[0]) + "\n"
            second = json.dumps(self.LINES[1])
            path.write_text(first + second[:20])
            spans, offset, bad = trace.read_trace(path)
            self.assertEqual((len(spans), bad), (1, []))
            path.write_text(first + second + "\n")
            spans, offset, bad = trace.read_trace(path, offset)
            self.assertEqual([s["stage"] for s in spans], ["accessibility_traversal"])
            self.assertEqual(trace.read_trace(Path(tmp, "missing"))[0], [])


class EventLogTests(unittest.TestCase):
    def make(self, lines):
        return eventlog.EventLog(lambda: "\n".join(json.dumps(l) if isinstance(l, dict) else l for l in lines))

    def test_partial_and_garbage_lines_are_skipped(self):
        log = self.make([{"event": "launch"}, '{"event": "tap", "contr', "garbage", {"event": "tap", "control": "a"}])
        self.assertEqual(len(log.events()), 2)
        self.assertEqual(log.count("a"), 1)

    def test_current_screen_follows_launch_and_screen_events(self):
        log = self.make([{"event": "launch"}, {"event": "screen", "name": "list"}])
        self.assertEqual(log.current_screen(), "list")
        log = self.make([{"event": "screen", "name": "list"}, {"event": "launch"}])
        self.assertEqual(log.current_screen(), "home")

    def test_settle_waits_for_late_events(self):
        events = [{"event": "launch"}]
        log = eventlog.EventLog(lambda: "\n".join(json.dumps(e) for e in events))
        ticks = [0]

        def sleep(_):
            ticks[0] += 1
            if ticks[0] == 3:
                events.append({"event": "tap", "control": "a"})
                events.append({"event": "state", "control": "a"})

        got = log.settle(1, 2, timeout=5, grace=0, sleep=sleep)
        self.assertEqual(len(got), 2)


def tap(control):
    return {"event": "tap", "control": control}


def state(control, **fields):
    return {"event": "state", "control": control, **fields}


class CheckLogTests(unittest.TestCase):
    EXPECTED = [{"event": "tap", "control": "btn_now"}, {"event": "state", "control": "btn_now", "status": "Now 1"}]

    def test_exact_hit_passes(self):
        self.assertEqual(check_log([tap("btn_now"), state("btn_now", status="Now 1")], self.EXPECTED), [])

    def test_double_tap_is_a_wrong_hit(self):
        failures = check_log([tap("btn_now"), tap("btn_now"), state("btn_now", status="Now 1")], self.EXPECTED)
        self.assertEqual([f.kind for f in failures], ["wrong_hit"])
        self.assertIn("2 times", failures[0].detail)

    def test_other_control_is_a_wrong_hit_and_a_lost_hit(self):
        failures = check_log([tap("btn_later")], self.EXPECTED)
        details = " ".join(f.detail for f in failures)
        self.assertIn("unexpected tap on btn_later", details)
        self.assertIn("btn_now fired 0 times", details)
        self.assertTrue(any(f.kind == "state" for f in failures))

    def test_state_not_reached(self):
        failures = check_log([tap("btn_now"), state("btn_now", status="Now 7")], self.EXPECTED)
        self.assertEqual([f.kind for f in failures], ["state"])

    def test_intermediate_states_are_allowed_between_expected_ones(self):
        expected = [{"event": "state", "control": "f", "text": "hi"}]
        self.assertEqual(check_log([state("f", text="h"), state("f", text="hi")], expected), [])

    def test_tap_order(self):
        expected = [tap("a"), tap("b")]
        self.assertEqual([f.kind for f in check_log([tap("b"), tap("a")], expected)], ["wrong_hit"])


class CheckUiTests(unittest.TestCase):
    sel = Selectors({"btn_now": "Apply now"})

    def els(self, *items):
        return [dict(i) for i in items]

    def test_missing_duplicate_and_stale(self):
        elements = self.els(
            {"identifier": "status", "label": "Now 1", "ref": "@e1"},
            {"identifier": "btn_now", "label": "Apply now", "ref": "@e2"},
            {"identifier": "btn_now", "label": "Apply now", "ref": "@e3"},
        )
        spec = {"present": ["status", "btn_now", "btn_later"], "values": {"status": "Now 2"}, "unique_refs": True}
        kinds = sorted(f.kind for f in check_ui(elements, spec, self.sel))
        self.assertEqual(kinds, ["duplicate", "missing", "stale"])

    def test_exposed_native_control_behind_overlay(self):
        elements = self.els({"label": "Export options"}, {"identifier": "btn_now", "label": "Apply now"})
        failures = check_ui(elements, {"absent": ["btn_now", "btn_later"]}, self.sel)
        self.assertEqual([f.kind for f in failures], ["exposed"])

    def test_obsolete_label_is_stale(self):
        failures = check_ui(self.els({"label": "Awaiting confirmation"}), {"absent_labels": ["Awaiting confirmation"]}, self.sel)
        self.assertEqual([f.kind for f in failures], ["stale"])

    def test_refs(self):
        no_ref = check_ui(self.els({"label": "a"}), {"unique_refs": True}, self.sel)
        self.assertEqual([f.kind for f in no_ref], ["refs"])
        shared = check_ui(self.els({"label": "a", "ref": "@e1"}, {"label": "b", "ref": "@e1"}), {"unique_refs": True}, self.sel)
        self.assertEqual([f.kind for f in shared], ["refs"])
        self.assertEqual(check_ui(self.els({"label": "a", "ref": "@e1"}, {"label": "b", "ref": "@e2"}), {"unique_refs": True}, self.sel), [])

    def test_label_counts_and_order(self):
        elements = self.els({"label": "Edit"}, {"label": "Edit"})
        self.assertEqual([f.kind for f in check_ui(elements, {"label_count": {"Edit": 3}}, self.sel)], ["missing"])
        self.assertEqual([f.kind for f in check_ui(elements, {"label_count": {"Edit": 1}}, self.sel)], ["duplicate"])
        rows = self.els({"identifier": "item_B"}, {"identifier": "item_A"})
        self.assertEqual([f.kind for f in check_ui(rows, {"order": ["item_A", "item_B"]}, self.sel)], ["order"])
        self.assertEqual(check_ui(rows, {"order": ["item_B", "item_A"]}, self.sel), [])

    def test_no_elements_at_all(self):
        self.assertEqual([f.kind for f in check_ui(None, {"present": ["a"]}, self.sel)], ["missing"])

    def test_selector_override_by_label(self):
        sel = Selectors({}, {"web_btn": {"label": "Web apply now"}})
        self.assertEqual(check_ui(self.els({"label": "Web apply now"}), {"present": ["web_btn"]}, sel), [])

    def test_identifier_prefix_for_resource_ids(self):
        sel = Selectors({}, {}, "com.example.app:id/")
        self.assertEqual(sel.key("btn_now"), ("identifier", "com.example.app:id/btn_now"))
        self.assertEqual(check_ui(self.els({"identifier": "com.example.app:id/btn_now"}), {"present": ["btn_now"]}, sel), [])
        # A bare name is not the app's resource id, so it does not count as present.
        self.assertEqual([f.kind for f in check_ui(self.els({"identifier": "btn_now"}), {"present": ["btn_now"]}, sel)],
                         ["missing"])

    def test_identifier_prefix_reaches_nested_arguments(self):
        sel = Selectors({}, {}, "p:id/")
        args = {"until": {"identifier": "row_1"}, "fields": [{"identifier": "f", "text": "x"}], "label": "L"}
        self.assertEqual(sel.qualify(args), {"until": {"identifier": "p:id/row_1"},
                                             "fields": [{"identifier": "p:id/f", "text": "x"}], "label": "L"})
        self.assertEqual(Selectors().qualify(args), args)

    def test_elements_of_shapes(self):
        self.assertEqual(elements_of({"ui": {"elements": [{"a": 1}]}}), [{"a": 1}])
        self.assertEqual(elements_of({"elements": [{"b": 2}]}), [{"b": 2}])
        self.assertIsNone(elements_of({"action": "x"}))


class DriverAttributeTests(unittest.TestCase):
    """The workloads name attributes as Tether's UI does; each driver is asked for its own name."""

    class Client:
        def __init__(self):
            self.asked = []

        def find(self, locator):
            return "/element/" + locator

        def wait_attribute(self, handle, name, expected):
            self.asked.append((handle, name, expected))
            return True

    def asked(self, platform):
        client = self.Client()
        selectors = Selectors()
        steps = [{"op": "wait_attr", "control": "status", "attr": "label", "equals": "Ready"},
                 {"op": "wait_attr", "control": "sw_flag", "attr": "value", "equals": "1"}]
        outcome = DriverBackend(client, selectors, platform=platform).run(
            steps, Context({}, None, selectors, {}, {}))
        self.assertEqual(outcome.errors, [])
        return client.asked

    def test_uiautomator2_reads_the_text_a_view_shows(self):
        self.assertEqual(self.asked("android"), [("/element/status", "text", "Ready"),
                                                 ("/element/sw_flag", "value", "1")])

    def test_webdriveragent_reads_the_label(self):
        self.assertEqual(self.asked("ios"), [("/element/status", "label", "Ready"),
                                             ("/element/sw_flag", "value", "1")])


class DriverSourceTests(unittest.TestCase):
    """A WebDriver page source is checked with the same selectors as Tether's answer."""

    SOURCE = ("<hierarchy><android.widget.Button class='android.widget.Button' text='Apply now' "
              "resource-id='com.example.bench.views:id/btn_now' enabled='true'/></hierarchy>")

    def setUp(self):
        self.selectors = Selectors(id_prefix="com.example.bench.views:id/")
        self.elements = elements_from_source(self.SOURCE)

    def test_android_view_ids_match_the_apps_prefix(self):
        self.assertEqual(self.elements[0]["identifier"], "com.example.bench.views:id/btn_now")
        self.assertEqual(check_ui(self.elements, {"present": ["btn_now"]}, self.selectors), [])

    def test_a_driver_answer_is_not_checked_for_refs(self):
        outcome = Outcome()
        outcome.elements.append(self.elements)
        workload = {"expect": {"ui": {"present": ["btn_now"], "unique_refs": True}}}
        ctx = Context({}, None, self.selectors, {}, {})
        self.assertEqual(verify_sample(workload, outcome, ctx, None, refs=False), [])
        self.assertEqual([f.kind for f in verify_sample(workload, outcome, ctx, None)], ["refs"])


if __name__ == "__main__":
    unittest.main()
