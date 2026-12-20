#!/usr/bin/env python3
"""Measure how fast and how correctly an MCP server drives many kinds of apps. Python 3.9+.

    bench.py run --platform ios --device UDID --mcp A=path/to/tether-mcp [--mcp B=...] ...
    bench.py trace-summary FILE
    bench.py list

See README.md in this folder for the whole procedure.
"""

import argparse
import json
import os
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))

from automationbench import config as cfg  # noqa: E402
from automationbench import report  # noqa: E402
from automationbench.devices import AndroidEmulator, IOSSimulator  # noqa: E402
from automationbench.runner import Run, Server, aggregate  # noqa: E402
from automationbench.servers import android_reader, is_slow  # noqa: E402
from automationbench.trace import STAGES, parse_spans, summarize_spans  # noqa: E402
from automationbench.webdriver import WebDriverClient  # noqa: E402
from automationbench.webserver import LogServer, PageServer  # noqa: E402


def split_named(values, what):
    named = {}
    for value in values or []:
        name, _, rest = value.partition("=")
        if not name or not rest:
            sys.exit(f"{what} wants NAME=VALUE, got {value!r}")
        named[name] = rest
    return named


def git_commit():
    try:
        return subprocess.check_output(["git", "rev-parse", "--short=8", "HEAD"], text=True,
                                       cwd=Path(__file__).resolve().parent).strip()
    except (subprocess.CalledProcessError, OSError):
        return None


def command_run(args):
    apps_cfg, workloads_cfg = cfg.load()
    device = IOSSimulator(args.device) if args.platform == "ios" else AndroidEmulator(args.device)
    chosen = [a for a in apps_cfg["apps"] if a["platform"] == args.platform]
    if args.apps:
        wanted = args.apps.split(",")
        unknown = [w for w in wanted if w not in {a["id"] for a in chosen}]
        if unknown:
            sys.exit(f"unknown apps {unknown}")
        chosen = [a for a in chosen if a["id"] in wanted]
    elif args.held_out:
        chosen = [a for a in chosen if a["held_out"]]
    else:
        chosen = [a for a in chosen if not a["held_out"]]
    page = None
    if any("safari" in a.get("capabilities", []) for a in chosen):
        page = PageServer()
        for app in chosen:
            if "safari" in app["capabilities"]:
                app["log_source"] = page.log_text
                app["on_launch"] = lambda dev, url=page.url: dev.open_url(url)

    log_server = None
    if any(a.get("log") == "http" for a in chosen):
        log_server = LogServer(args.log_port)
        for app in chosen:
            if app.get("log") == "http":
                app["log_source"] = log_server.log_text

    servers = []
    envs = {}
    for item in args.env or []:
        name, _, rest = item.partition(":")
        key, _, value = rest.partition("=")
        envs.setdefault(name, {})[key] = value
    daemons = split_named(args.daemon, "--daemon")
    trace_dir = Path(args.trace_dir) if args.trace_dir else None
    if trace_dir:
        trace_dir.mkdir(parents=True, exist_ok=True)
    for name, command in split_named(args.mcp, "--mcp").items():
        servers.append(Server(name, command, envs.get(name), daemons.get(name),
                              trace_dir / f"{name}.trace" if trace_dir else None, device=getattr(device, "mcp_id", device.ident)))
    readers = {}
    if args.platform == "android":
        # A host without the Android agent reads every screen with uiautomator, about 2 s a read:
        # its numbers measure that fallback, not the server.
        readers = {s.name: android_reader(s.daemon_path, s.env) for s in servers}
        for name, reader in readers.items():
            print(f"{name}: Android UI reader {reader}", flush=True)
        slow = [name for name, reader in readers.items() if is_slow(reader)]
        if slow and not args.allow_slow_android_reader:
            sys.exit(f"{', '.join(slow)} would read Android screens with uiautomator (see above). Build the "
                     "server with `build_fixtures.py server` so the folder keeps TetherAndroidAgent.dex, or pass "
                     "--allow-slow-android-reader to measure the fallback on purpose.")
    driver = WebDriverClient(args.driver, strategy=args.driver_strategy) if args.driver else None
    all_servers = list(servers) + (["driver"] if driver else [])
    if not all_servers:
        sys.exit("give at least one --mcp NAME=PATH or --driver SESSION_URL")
    options = {"apps": chosen, "samples": args.samples, "blocks": args.blocks, "warmup": args.warmup,
               "only": args.workloads.split(",") if args.workloads else None, "group": args.group,
               "measure_app": True}
    run = Run(device, all_servers, apps_cfg, workloads_cfg, options, driver=driver)
    try:
        for server in servers:
            print(f"starting {server.name}", flush=True)
            server.start()
        started = time.time()
        run.execute()
    finally:
        for server in servers:
            server.stop()
        if page:
            page.stop()
        if log_server:
            log_server.stop()
        if driver:
            driver.close()
    rows = aggregate(run.results)
    for row in rows:
        if row["server"] in readers:
            row["android_reader"] = readers[row["server"]]
    meta = {
        "commit": git_commit(), "platform": args.platform, "device": device.name,
        "samples_per_server": args.samples, "blocks": args.blocks, "warmup": args.warmup,
        "servers": {s.name: {"command": Path(s.command).name,
                             **({"android_reader": readers[s.name]} if s.name in readers else {})}
                    for s in servers},
        "driver": bool(driver), "held_out": args.held_out, "seconds": round(time.time() - started),
    }
    out = Path(args.out) if args.out else Path(__file__).resolve().parent / "results" / f"{args.platform}-{int(time.time())}.json"
    out.parent.mkdir(parents=True, exist_ok=True)
    report.dump(out, meta, rows, run.skipped)
    print(report.table(rows))
    stages = report.stage_table(rows)
    if stages:
        print("\nHost stages (from TETHER_TRACE_FILE)\n" + stages)
    failed = [r for r in rows if r["success_rate"] != 1.0 or r["setup_failures"]]
    print(f"\n{len(rows)} rows, {sum(r['n'] for r in rows)} samples; {len(failed)} rows with failed samples or setup failures; JSON: {out.name}")
    for row in failed:
        for item in row["evidence"][:2]:
            print(f"  FAIL {row['app']}/{row['workload']}/{row['server']}: {item['failures'][:2]}")


def command_trace_summary(args):
    spans, bad = parse_spans(Path(args.file).read_text())
    summary = summarize_spans(spans)
    for stage, s in summary.items():
        print(f"{stage:<26} n={s['n']:<6} p50 {s['p50']:9.3f}  p95 {s['p95']:9.3f}  total {s['total_ms']:10.1f} ms")
    if bad:
        print(f"{len(bad)} unreadable lines, first at line {bad[0]}")


def command_report(args):
    """Print one table from several result files (a long run is split to fit a device slot)."""
    rows, metas = [], []
    for name in args.files:
        data = json.loads(Path(name).read_text())
        rows.extend(data["results"])
        metas.append(data["meta"])
    print(report.table(rows))
    stages = report.stage_table(rows)
    if stages:
        print("\nHost stages\n" + stages)
    failed = [r for r in rows if r["success_rate"] != 1.0 or r["setup_failures"]]
    print(f"\n{len(rows)} rows, {sum(r['n'] for r in rows)} samples from {len(metas)} files; "
          f"{len(failed)} rows with failed samples or setup failures")


def command_list(args):
    apps_cfg, workloads_cfg = cfg.load()
    for app in apps_cfg["apps"]:
        print(f"{app['platform']:8} {app['id']:16} {'held-out' if app['held_out'] else '        '}  {app['title']}")
    for w in workloads_cfg["workloads"]:
        print(f"{w['group']:12} {w['id']:28} {w['title']}")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = parser.add_subparsers(dest="command", required=True)
    run = sub.add_parser("run", help="run the workloads")
    run.add_argument("--platform", choices=["ios", "android"], required=True)
    run.add_argument("--device", required=True, help="TetherTest- simulator UDID or emulator adb serial")
    run.add_argument("--mcp", action="append", metavar="NAME=PATH", help="a tether-mcp (or other MCP stdio) command; repeat for A/B")
    run.add_argument("--daemon", action="append", metavar="NAME=PATH", help="start this host for the named server")
    run.add_argument("--env", action="append", metavar="NAME:KEY=VALUE", help="environment for the named server (and its host)")
    run.add_argument("--driver", metavar="SESSION_URL", help="a WebDriverAgent or Appium session to compare with")
    run.add_argument("--driver-strategy", default="accessibility id")
    run.add_argument("--apps", help="comma-separated app ids (default: the apps that are not held out)")
    run.add_argument("--held-out", action="store_true", help="run only the held-out apps, for final validation")
    run.add_argument("--workloads", help="comma-separated workload ids")
    run.add_argument("--group", choices=["micro", "read_mostly"])
    run.add_argument("--log-port", type=int, default=LogServer.DEFAULT_PORT,
                     help="port of the event-log collector for React Native and Flutter fixtures")
    run.add_argument("--samples", type=int, default=20, help="samples per server and workload (default 20)")
    run.add_argument("--blocks", type=int, default=2, help="A/B then B/A blocks (default 2)")
    run.add_argument("--warmup", type=int, default=1, help="untimed samples before each block")
    run.add_argument("--allow-slow-android-reader", action="store_true",
                     help="run Android against a host without TetherAndroidAgent.dex; its rows are marked")
    run.add_argument("--trace-dir", help="give each server a TETHER_TRACE_FILE here and summarise its stages")
    run.add_argument("--out", help="JSON results path (default results/<platform>-<time>.json)")
    run.set_defaults(fn=command_run)
    trace = sub.add_parser("trace-summary", help="summarise a stage trace file")
    trace.add_argument("file")
    trace.set_defaults(fn=command_trace_summary)
    merged = sub.add_parser("report", help="print one table from several result files")
    merged.add_argument("files", nargs="+")
    merged.set_defaults(fn=command_report)
    listing = sub.add_parser("list", help="list apps and workloads")
    listing.set_defaults(fn=command_list)
    args = parser.parse_args()
    if args.command == "run" and args.samples < 1:
        parser.error("--samples must be at least 1")
    args.fn(args)


if __name__ == "__main__":
    main()
