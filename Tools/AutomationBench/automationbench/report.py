"""The readable table and the JSON of a run."""

import json


def _ms(value):
    return "-" if value is None else f"{value:,.1f}"


def _mb(resources, name, key):
    entry = resources.get(name)
    return "-" if not entry else (f"{entry[key]:.1f}" if key == "cpu_s" else f"{entry[key]:.0f}")


def host_total(resources, key):
    """Helper and host together."""
    parts = [resources[n] for n in ("helper", "host") if n in resources]
    if not parts:
        return "-"
    total = sum(p[key] for p in parts)
    return f"{total:.1f}" if key == "cpu_s" else f"{total:.0f}"


def table(rows, compare=None):
    """One line per app, workload and server. Columns: n, p50, p95, mean (ms, over every sample,
    failures included), calls per sample, ok rate, then samples with a stale response, a missing
    or duplicate element, a wrong hit, a call error; CPU seconds and peak MiB of the host
    (helper + daemon) and of the app."""
    header = ["app", "workload", "server", "n", "p50", "p95", "mean", "calls", "ok%", "stale", "miss", "dup",
              "hit", "err", "hostCPU", "hostMB", "appCPU", "appMB"]
    lines = [header]
    for row in sorted(rows, key=lambda r: (r["app"], r["workload"], r["server"])):
        f = row["failed_samples"]
        res = row["resources"]
        label = row["server"]
        if row["equivalent"] is False:
            label += "*"
        if row.get("android_reader", "agent") != "agent":
            label += "!"
        lines.append([
            row["app"], row["workload"], label, str(row["n"]),
            _ms(row["all"]["p50"]), _ms(row["all"]["p95"]), _ms(row["all"]["mean"]), f"{row['calls']:.1f}",
            "-" if row["success_rate"] is None else f"{100 * row['success_rate']:.0f}",
            str(f["stale"]), str(f["missing"] + f["refs"]), str(f["duplicate"] + f["exposed"]),
            str(f["wrong_hit"] + f["state"]), str(f["error"]),
            host_total(res, "cpu_s"), host_total(res, "peak_mb"), _mb(res, "app", "cpu_s"), _mb(res, "app", "peak_mb"),
        ])
    widths = [max(len(line[i]) for line in lines) for i in range(len(header))]
    out = []
    for number, line in enumerate(lines):
        cells = [c.ljust(widths[i]) if i < 3 else c.rjust(widths[i]) for i, c in enumerate(line)]
        out.append("  ".join(cells))
        if number == 0:
            out.append("  ".join("-" * w for w in widths))
    slow = sorted({f"{r['server']}: {r['android_reader']}" for r in rows if r.get("android_reader", "agent") != "agent"})
    if slow:
        out.append("! not read by the on-device Android reader (" + "; ".join(slow) + ")")
    if any(r["equivalent"] is False for r in rows):
        out.append("* the WebDriver work is not equivalent to the MCP work; see the note in the JSON")
    return "\n".join(out)


def stage_table(rows):
    """p50 and p95 per host stage, for the runs that carried a trace."""
    out = []
    for row in sorted(rows, key=lambda r: (r["app"], r["workload"], r["server"])):
        if not row["stages"]:
            continue
        out.append(f"{row['app']} / {row['workload']} / {row['server']}")
        for stage, s in row["stages"].items():
            out.append(f"    {stage:<26} n={s['n']:<5} p50 {_ms(s['p50']):>9}  p95 {_ms(s['p95']):>9} ms")
    return "\n".join(out)


def dump(path, meta, rows, skipped):
    with open(path, "w") as stream:
        json.dump({"meta": meta, "results": rows, "skipped": skipped}, stream, indent=1, default=str)
