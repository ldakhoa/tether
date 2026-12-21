"""Run workloads against one or more servers on the same booted device, in A/B then B/A blocks."""

import math
import os
import subprocess
import tempfile
import time
from pathlib import Path

from . import config as cfg
from . import resources
from .engine import Context, DriverBackend, McpBackend, ensure_screen, verify_sample
from .eventlog import EventLog
from .mcpclient import McpClient
from .stats import summarize
from .trace import read_trace, summarize_spans
from .verify import KINDS


class Server:
    """One MCP server under test: the stdio helper and, if the runner starts it, its host."""

    def __init__(self, name, command, env=None, daemon=None, trace_file=None, device=None):
        self.name = name
        self.command = command
        self.env = dict(env or {})
        self.daemon_path = daemon
        self.trace_file = trace_file
        self.daemon = None
        self.client = None
        self.device = device
        self.tmp = None
        self.trace_offset = 0

    def start(self):
        if self.trace_file:
            Path(self.trace_file).write_text("")
            self.env["TETHER_TRACE_FILE"] = str(self.trace_file)
        if self.daemon_path:
            self.tmp = tempfile.mkdtemp(prefix="bench-host-")
            socket_path = f"{self.tmp}/m.sock"
            self.daemon = subprocess.Popen(
                [self.daemon_path, "--socket", socket_path, "--allow", "all", "--detached",
                 "--state-dir", f"{self.tmp}/state"],
                stdout=open(f"{self.tmp}/daemon.log", "w"), stderr=subprocess.STDOUT,
                env={**os.environ, **{k: v for k, v in self.env.items()
                                      if k == "TETHER_TRACE_FILE" or k.startswith("TETHER_ANDROID_")}},
            )
            for _ in range(300):
                if os.path.exists(socket_path):
                    break
                if self.daemon.poll() is not None:
                    raise RuntimeError(f"{self.name}: the host exited at startup")
                time.sleep(0.1)
            self.env["TETHER_MCP_SOCKET"] = socket_path
        self.client = McpClient(self.command, env=self.env, device=self.device, name=self.name)
        self.client.initialize()

    def stop(self):
        if self.client:
            self.client.close()
        if self.daemon:
            self.daemon.terminate()
            try:
                self.daemon.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.daemon.kill()

    def pids(self):
        return {"helper": self.client.pid if self.client else None,
                "host": self.daemon.pid if self.daemon else None}

    def new_spans(self):
        if not self.trace_file:
            return []
        spans, self.trace_offset, _ = read_trace(self.trace_file, self.trace_offset)
        return spans


def host_reader(server, device, app_bundle_getter):
    """A function for `resources.Meter`: CPU and RSS of the helper, the host and the app."""
    def read():
        out = {}
        for name, pid in server.pids().items():
            if not pid:
                continue
            total_cpu, total_rss = 0.0, 0
            for member in resources.process_tree_macos(pid):
                stat = resources.process_stats_macos(member)
                if stat:
                    total_cpu += stat[0]
                    total_rss += stat[1]
            if total_rss:
                out[name] = (total_cpu, total_rss)
        pid = app_bundle_getter()
        if pid:
            stat = device.stats(pid)
            if stat:
                out["app"] = stat
        return out
    return read


class Run:
    def __init__(self, device, servers, apps, workloads, options, driver=None, log=print):
        self.device = device
        self.servers = servers
        self.apps_cfg = apps
        self.workloads_cfg = workloads
        self.options = options
        self.driver = driver
        self.log = log
        self.results = {}
        self.skipped = []
        self.setup_failures = {}

    # -- backends and contexts ----------------------------------------------------------------
    def backend(self, server, selectors):
        if server == "driver":
            return DriverBackend(self.driver, selectors, platform=self.device.platform)
        return McpBackend(server.client, selectors)

    def app_log(self, app):
        bundle = app["bundle"]
        if app.get("log") == "none":
            return EventLog(lambda: "")
        if "log_source" in app:
            return EventLog(app["log_source"])
        return EventLog(lambda: self.device.read_log(bundle))

    # -- the whole run ------------------------------------------------------------------------
    def execute(self):
        names = [s.name if s != "driver" else "driver" for s in self.servers]
        for app in self.options["apps"]:
            workloads, skipped = cfg.applicable(self.workloads_cfg, app, self.options.get("only"), self.options.get("group"))
            self.skipped.extend((app["id"], w, why) for w, why in skipped)
            defaults = cfg.app_defaults(self.apps_cfg, self.workloads_cfg, app)
            selectors = cfg.selectors_for(self.apps_cfg, app)
            ctx = Context(app, self.app_log(app), selectors, defaults,
                          self.apps_cfg["platform_values"][self.device.platform], self.device)
            for workload in workloads:
                self.log(f"[{app['id']}] {workload['id']}")
                blocks = self.options["blocks"]
                per_block = max(1, math.ceil(self.options["samples"] / blocks))
                for block in range(blocks):
                    order = self.servers if block % 2 == 0 else list(reversed(self.servers))
                    for server in order:
                        self.turn(server, app, workload, ctx, selectors, per_block, block)
        return self.results

    def turn(self, server, app, workload, ctx, selectors, count, block):
        name = "driver" if server == "driver" else server.name
        backend = self.backend(server, selectors)
        if server == "driver" and not workload.get("driver", {}).get("timed"):
            if (app["id"], workload["id"], "no WebDriver equivalent") not in self.skipped:
                self.skipped.append((app["id"], workload["id"], "no WebDriver equivalent"))
            return
        self.restart_app(app, workload, ctx)
        record = self.results.setdefault((app["id"], workload["id"], name), {
            "samples": [], "resources": [], "spans": [], "setup_failures": 0,
            "equivalent": workload.get("driver", {}).get("equivalent") if server == "driver" else None,
            "note": workload.get("driver", {}).get("note") if server == "driver" else None,
        })
        meter = None
        if server != "driver":
            meter = resources.Meter(host_reader(server, self.device, lambda: self.device.pid(app["bundle"])))
            server.new_spans()
            meter.start()
        elif self.options.get("measure_app"):
            meter = resources.Meter(host_reader(_NoServer(), self.device, lambda: self.device.pid(app["bundle"])))
            meter.start()
        for index in range(-self.options["warmup"], count):
            sample = self.sample(backend, server, app, workload, ctx)
            if index < 0:
                continue
            if sample is None:
                record["setup_failures"] += 1
            else:
                record["samples"].append(sample)
        if meter:
            record["resources"].append(meter.stop())
        if server != "driver":
            record["spans"].extend(server.new_spans())

    def restart_app(self, app, workload, ctx):
        """Relaunch the app and wait until it says it is up: a `launch` event newer than the last one
        (fixtures that have a log), or a fixed pause (system apps, which have none)."""
        def last_launch():
            stamps = [e.get("t", 0) for e in ctx.log.events() if e.get("event") == "launch"]
            return max(stamps) if stamps else -1

        before = last_launch()
        self.device.launch(app["bundle"], app.get("launch_args", []),
                           **({"activity": app["activity"]} if "activity" in app else {}))
        if app.get("log") != "none" and "log_source" not in app or app.get("log") == "http":
            deadline = time.monotonic() + app.get("launch_timeout_s", 20)
            while last_launch() <= before and time.monotonic() < deadline:
                time.sleep(0.1)
        time.sleep(app.get("settle_s", 1.0 if app.get("kind") == "fixture" else 1.5))
        if app.get("on_launch"):
            app["on_launch"](self.device)

    def sample(self, backend, server, app, workload, ctx):
        fixture_screens = self.apps_cfg["screens"]
        start = workload.get("start", "home")
        if start in fixture_screens and app.get("log") != "none":
            reached = ensure_screen(backend, ctx, fixture_screens, start)
            if not reached and start == "home":
                # A previous sample left the app somewhere it cannot navigate back from: start it afresh.
                self.restart_app(app, workload, ctx)
                reached = ensure_screen(backend, ctx, fixture_screens, start)
            if not reached:
                self.log(f"  setup failed: could not reach {start} (screen {ctx.log.current_screen()}, "
                         f"last events {ctx.log.events()[-3:]})")
                return None
        elif app.get("relaunch_each_sample"):
            self.restart_app(app, workload, ctx)
        ctx.start_sample()
        mode = "driver" if server == "driver" else "mcp"
        steps_key = "timed"
        if mode == "driver":
            spec = workload["driver"]
            setup, timed = spec.get("setup", []), spec["timed"]
        else:
            setup, timed = workload.get("setup", []), workload["timed"]
        if setup:
            setup_outcome = backend.run(setup, ctx)
            if setup_outcome.errors:
                self.log(f"  setup failed: {setup_outcome.errors[0].detail}")
                return None
        mark = ctx.log.mark()
        outcome = backend.run(timed, ctx)
        failures = verify_sample(workload, outcome, ctx, mark, refs=mode != "driver")
        evidence = None
        if failures:
            evidence = {
                "response": outcome.last_text[:3000],
                "seen": [e.get("identifier") or e.get("label") for e in (outcome.last_elements() or [])][:80],
                "log": ctx.log.since(mark)[:20],
                "expected": ctx.expand(workload.get("expect", {}).get("log", [])) if "log" in workload.get("expect", {}) else None,
            }
        for step in workload.get("teardown", []):
            backend.run([step], ctx)
        return {
            "ms": outcome.elapsed_ms, "calls": outcome.calls, "ok": not failures,
            "failures": [{"kind": f.kind, "detail": f.detail} for f in failures],
            "bytes": outcome.sizes, "evidence": evidence,
            "raw": outcome.last_text[:1200],
        }


class _NoServer:
    def pids(self):
        return {}


def aggregate(results):
    """Per (app, workload, server): timing statistics over every sample, failures counted."""
    rows = []
    for (app, workload, server), record in results.items():
        samples = record["samples"]
        times = [s["ms"] for s in samples]
        ok_times = [s["ms"] for s in samples if s["ok"]]
        counts = {kind: 0 for kind in KINDS}
        for sample in samples:
            for kind in {f["kind"] for f in sample["failures"]}:
                counts[kind] += 1
        merged = resources.merge(record["resources"])
        rows.append({
            "app": app, "workload": workload, "server": server,
            "samples_ms": times, "n": len(samples), "setup_failures": record["setup_failures"],
            "all": summarize(times), "ok_only": summarize(ok_times),
            "calls": (sum(s["calls"] for s in samples) / len(samples)) if samples else 0,
            "success_rate": (sum(1 for s in samples if s["ok"]) / len(samples)) if samples else None,
            "failed_samples": counts,
            "bytes_p50": summarize([s["bytes"] for s in samples])["p50"],
            "resources": merged,
            "equivalent": record["equivalent"], "note": record["note"],
            "stages": summarize_spans(record["spans"]) if record["spans"] else None,
            "raw_example": next((s["raw"] for s in samples if s.get("raw")), None),
            "evidence": [
                {"failures": s["failures"], **(s["evidence"] or {})} for s in samples if not s["ok"]
            ][:5],
        })
    return rows
