#!/usr/bin/env python3
"""Draws the charts of `docs/benchmarks.md`: how long a whole task takes an agent.

Every bar is the median of five runs in seconds, and the thin line over its end runs from the
fastest of those runs to the slowest. After each time the chart says how it compares with the
first bar of its group. All bars of one chart share one scale. Run it from the checkout root after
changing the numbers below:

    python3 docs/benchmarks/chart.py

It writes a light and a dark SVG per chart beside this file.
"""

from pathlib import Path

HAIKU = "Claude Code (Haiku 5.5)"
FABLE = "Claude Code (Fable 5.2)"
GEMINI = "Gemini in Antigravity (Gemini 4 Hydrogen, low)"

BEFORE = "Before"
AFTER = "After"
GOAL = "After, with run_goal"
TOOLS = "One tool call per action"
STEPS = "run_steps"
ASKED = "tether goal"
REPLAYED = "tether steps"

# The colour each way of working keeps in every chart: the starting point is neutral, the way
# without a second model is the accent, the way that hands the goal to a small model is violet.
ROLE = {BEFORE: "bar", TOOLS: "bar", AFTER: "accent", STEPS: "accent", REPLAYED: "accent", GOAL: "second", ASKED: "second"}

# (way, median, fastest, slowest) in seconds, five runs each.
CHARTS = {
    "ways": [
        (
            "Settings",
            [
                (HAIKU, [(BEFORE, 31.0, 26.0, 37.9), (AFTER, 22.3, 21.2, 25.8), (GOAL, 26.1, 24.4, 46.6)]),
                (FABLE, [(BEFORE, 39.5, 36.8, 43.6), (AFTER, 31.0, 30.5, 34.2), (GOAL, 34.0, 31.5, 40.0)]),
                (GEMINI, [(BEFORE, 40.0, 37.2, 44.7), (AFTER, 37.6, 32.3, 48.2), (GOAL, 35.5, 32.3, 44.3)]),
            ],
        ),
        (
            "Lakeside",
            [
                (HAIKU, [(BEFORE, 23.6, 22.2, 27.6), (AFTER, 25.5, 21.0, 26.6), (GOAL, 21.4, 20.4, 26.1)]),
                (FABLE, [(BEFORE, 32.4, 31.4, 33.3), (AFTER, 27.1, 25.5, 29.0), (GOAL, 26.2, 25.6, 34.8)]),
                (GEMINI, [(BEFORE, 45.7, 33.7, 61.7), (AFTER, 45.5, 32.6, 52.2), (GOAL, 27.5, 26.3, 29.6)]),
            ],
        ),
        (
            "Long",
            [
                (HAIKU, [(BEFORE, 59.7, 51.7, 68.3), (AFTER, 60.4, 53.1, 65.1), (GOAL, 71.5, 49.2, 80.4)]),
                (FABLE, [(BEFORE, 77.4, 73.4, 84.5), (AFTER, 65.6, 63.9, 77.2), (GOAL, 75.8, 72.8, 91.0)]),
                (GEMINI, [(BEFORE, 100.7, 84.5, 121.2), (AFTER, 84.6, 83.0, 124.7), (GOAL, 63.4, 58.3, 90.6)]),
            ],
        ),
    ],
    "steps": [
        (
            "Settings",
            [
                (HAIKU, [(TOOLS, 24.1, 21.5, 29.1), (STEPS, 35.5, 23.3, 45.2)]),
                (FABLE, [(TOOLS, 26.2, 24.2, 31.8), (STEPS, 26.2, 23.6, 34.2)]),
                (GEMINI, [(TOOLS, 41.0, 37.7, 48.2), (STEPS, 34.5, 32.5, 35.6)]),
            ],
        ),
        (
            "Lakeside",
            [
                (HAIKU, [(TOOLS, 24.8, 22.7, 33.7), (STEPS, 24.1, 18.8, 36.5)]),
                (FABLE, [(TOOLS, 23.1, 21.8, 30.4), (STEPS, 21.0, 20.1, 27.3)]),
                (GEMINI, [(TOOLS, 41.9, 35.4, 52.4), (STEPS, 29.1, 26.9, 32.9)]),
            ],
        ),
        (
            "Long",
            [
                (HAIKU, [(TOOLS, 70.3, 58.2, 73.8), (STEPS, 74.7, 67.8, 88.4)]),
                (FABLE, [(TOOLS, 62.8, 57.9, 65.7), (STEPS, 58.0, 57.4, 82.3)]),
                (GEMINI, [(TOOLS, 91.9, 83.7, 121.0), (STEPS, 79.5, 70.2, 96.7)]),
            ],
        ),
    ],
    "replay": [
        (
            "Settings",
            [
                (HAIKU, [(ASKED, 25.8, 18.2, 29.6), (REPLAYED, 12.2, 11.6, 15.3)]),
                (GEMINI, [(ASKED, 26.6, 24.6, 28.7), (REPLAYED, 12.3, 11.2, 13.2)]),
            ],
        ),
        (
            "Lakeside",
            [
                (HAIKU, [(ASKED, 15.2, 14.5, 19.3), (REPLAYED, 9.4, 9.2, 11.5)]),
                (GEMINI, [(ASKED, 22.5, 21.0, 23.1), (REPLAYED, 9.6, 9.2, 10.9)]),
            ],
        ),
        (
            "Long",
            [
                (HAIKU, [(ASKED, 48.4, 44.2, 51.6), (REPLAYED, 27.9, 27.5, 29.2)]),
                (GEMINI, [(ASKED, 51.7, 49.2, 60.9), (REPLAYED, 26.7, 26.1, 29.0)]),
            ],
        ),
    ],
}

TITLES = {
    "ways": "Median time of a task, by agent, before and after",
    "steps": "Median time of a task, one tool call per action against run_steps",
    "replay": "Median time of a task, a goal handed to a model against its saved steps run again",
}

THEMES = {
    "light": {
        "ink": "#191919",
        "quiet": "#666666",
        "axis": "#c2c2c2",
        "accent": "#257de0",
        "second": "#8250df",
        "bar": "#a8a8a8",
    },
    "dark": {
        "ink": "#efefef",
        "quiet": "#9c9c9c",
        "axis": "#474747",
        "accent": "#338ced",
        "second": "#a371f7",
        "bar": "#6e6e6e",
    },
}

WIDTH = 900
LABELS = 190  # width of the column that names the way of working
VALUES = 170  # room right of the longest bar for its number and its comparison
ROW = 24
BAR = 14
TASK = 30  # height of a task's heading
AGENT = 24  # height of an agent's heading
GAP = 10  # space under an agent's rows
BREAK = 14  # extra space under a task
FONT = 'system-ui, -apple-system, "Segoe UI", Helvetica, Arial, sans-serif'


def comparison(seconds: float, first: float) -> str:
    """How a time compares with the first time of its group, in words."""
    slower = seconds / first
    if round(slower, 1) == 1.0:
        return "about the same"
    if slower > 1:
        return f"{slower:.1f}× slower"
    return f"{first / seconds:.1f}× faster"


def bar(x: float, y: float, length: float, colour: str) -> str:
    """A bar that is square at the baseline and rounded at its data end."""
    r = min(4.0, length / 2)
    end = x + length
    return (
        f'<path d="M{x:.1f} {y:.1f}H{end - r:.1f}A{r} {r} 0 0 1 {end:.1f} {y + r:.1f}'
        f'V{y + BAR - r:.1f}A{r} {r} 0 0 1 {end - r:.1f} {y + BAR:.1f}H{x:.1f}Z" fill="{colour}"/>'
    )


def spread(x1: float, x2: float, y: float, colour: str) -> str:
    """The line from the fastest run to the slowest, with a tick at each end."""
    return (
        f'<path d="M{x1:.1f} {y:.1f}H{x2:.1f}M{x1:.1f} {y - 3.5:.1f}V{y + 3.5:.1f}'
        f'M{x2:.1f} {y - 3.5:.1f}V{y + 3.5:.1f}" stroke="{colour}" stroke-width="1.2" fill="none"/>'
    )


def draw(name: str, theme: dict) -> str:
    tasks = CHARTS[name]
    longest = max(slowest for _, agents in tasks for _, rows in agents for _, _, _, slowest in rows)
    scale = (WIDTH - LABELS - VALUES) / longest
    height = sum(
        TASK + BREAK + sum(AGENT + ROW * len(rows) + GAP for _, rows in agents) for _, agents in tasks
    ) - BREAK - GAP
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" '
        f'height="{height}" font-family=\'{FONT}\' font-size="13" role="img">',
        f"<title>{TITLES[name]}</title>",
    ]
    y = 0.0
    for task, agents in tasks:
        out.append(f'<text x="0" y="{y + 17:.1f}" font-size="15" font-weight="600" fill="{theme["ink"]}">{task}</text>')
        y += TASK
        for agent, rows in agents:
            out.append(f'<text x="0" y="{y + 15:.1f}" font-weight="600" fill="{theme["ink"]}">{agent}</text>')
            y += AGENT
            out.append(
                f'<line x1="{LABELS}" x2="{LABELS}" y1="{y - 2:.1f}" y2="{y + ROW * len(rows) - 2:.1f}" '
                f'stroke="{theme["axis"]}" stroke-width="1"/>'
            )
            first = rows[0][1]
            for index, (way, median, fastest, slowest) in enumerate(rows):
                middle = y + (ROW - 4) / 2
                note = "" if index == 0 else f'<tspan fill="{theme["quiet"]}"> · {comparison(median, first)}</tspan>'
                out.append(
                    f'<text x="{LABELS - 10}" y="{middle + 4.5:.1f}" text-anchor="end" fill="{theme["ink"]}">{way}</text>'
                )
                out.append(bar(LABELS + 0.5, middle - BAR / 2, median * scale, theme[ROLE[way]]))
                out.append(spread(LABELS + fastest * scale, LABELS + slowest * scale, middle, theme["ink"]))
                out.append(
                    f'<text x="{LABELS + slowest * scale + 8:.1f}" y="{middle + 4.5:.1f}" fill="{theme["ink"]}">'
                    f"{median:.1f} s{note}</text>"
                )
                y += ROW
            y += GAP
        y += BREAK
    out.append("</svg>")
    return "\n".join(out) + "\n"


def main() -> None:
    here = Path(__file__).parent
    for name in CHARTS:
        for appearance, theme in THEMES.items():
            (here / f"{name}-{appearance}.svg").write_text(draw(name, theme), encoding="utf-8")


if __name__ == "__main__":
    main()
