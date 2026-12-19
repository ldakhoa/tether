#!/usr/bin/env python3
"""Draws the chart of confirmed-tap medians that the repository's README shows.

Each test gets its own group of bars, and a client appears only in the tests it was measured in,
so the chart has no empty cells. All groups share one scale. Run it from the checkout root after
changing the numbers below:

    python3 Tools/TapTiming/chart.py

It writes `tap-times-light.svg` and `tap-times-dark.svg` beside this file and prints the text
alternative for the README's `alt` attribute.
"""

from pathlib import Path

# The client the chart is about. Its bars take the accent colour.
SUBJECT = "Tether MCP (49ed3e1a)"

# Median in milliseconds of 20 warm actions. † marks earlier runs on the same fixture.
TESTS = [
    (
        "ID + new label",
        [
            ("Tether MCP (49ed3e1a)", 109.1),
            ("WebDriverAgent 17.3.2", 359.9),
            ("Appium 4.1.0", 366.5),
            ("Appium MCP 1.99.5 †", 372.4),
            ("Tether MCP 0.6.1 †", 1151.6),
        ],
    ),
    (
        "Ref + updated screen",
        [
            ("Tether MCP (49ed3e1a)", 264.2),
            ("WebDriverAgent 17.3.2", 402.2),
            ("Appium 4.1.0", 405.8),
            ("Tether MCP (dfe8d93d)", 533.3),
            ("Mobile MCP 1.0.22 †", 777.9),
            ("Tether MCP 0.6.1 †", 876.0),
            ("XcodeBuildMCP 2.7.0 †", 2418.1),
        ],
    ),
    (
        "Coordinates + updated screen",
        [
            ("Tether MCP (49ed3e1a)", 174.3),
            ("iOS Simulator MCP 2.2.1 †", 342.4),
            ("WebDriverAgent 17.3.2", 417.8),
            ("Appium 4.1.0", 425.3),
            ("Mobile MCP 1.0.22 †", 782.1),
            ("Tether MCP 0.6.1 †", 827.3),
        ],
    ),
]

THEMES = {
    "light": {
        "ink": "#191919",
        "quiet": "#666666",
        "axis": "#c2c2c2",
        "accent": "#257de0",
        "bar": "#a8a8a8",
    },
    "dark": {
        "ink": "#efefef",
        "quiet": "#9c9c9c",
        "axis": "#474747",
        "accent": "#338ced",
        "bar": "#6e6e6e",
    },
}

WIDTH = 900
LABELS = 214  # width of the column of client names
VALUES = 86  # room right of the longest bar for its number
ROW = 26
BAR = 16
HEADING = 26
GAP = 22
FONT = 'system-ui, -apple-system, "Segoe UI", Helvetica, Arial, sans-serif'


def bar(x: float, y: float, length: float, colour: str) -> str:
    """A bar that is square at the baseline and rounded at its data end."""
    r = min(4.0, length / 2)
    end = x + length
    return (
        f'<path d="M{x:.1f} {y:.1f}H{end - r:.1f}A{r} {r} 0 0 1 {end:.1f} {y + r:.1f}'
        f'V{y + BAR - r:.1f}A{r} {r} 0 0 1 {end - r:.1f} {y + BAR:.1f}H{x:.1f}Z" fill="{colour}"/>'
    )


def draw(theme: dict) -> str:
    longest = max(ms for _, rows in TESTS for _, ms in rows)
    scale = (WIDTH - LABELS - VALUES) / longest
    height = sum(HEADING + ROW * len(rows) for _, rows in TESTS) + GAP * (len(TESTS) - 1)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" '
        f'height="{height}" font-family=\'{FONT}\' font-size="13" role="img">',
        "<title>Median time of a confirmed tap, by client and test</title>",
    ]
    y = 0.0
    for name, rows in TESTS:
        out.append(f'<text x="0" y="{y + 15:.1f}" font-size="14" font-weight="600" fill="{theme["ink"]}">{name}</text>')
        y += HEADING
        out.append(
            f'<line x1="{LABELS}" x2="{LABELS}" y1="{y - 2:.1f}" y2="{y + ROW * len(rows) - 2:.1f}" '
            f'stroke="{theme["axis"]}" stroke-width="1"/>'
        )
        for client, ms in sorted(rows, key=lambda row: row[1]):
            subject = client == SUBJECT
            weight = ' font-weight="600"' if subject else ""
            middle = y + (ROW - 4) / 2 + 4.5
            out.append(
                f'<text x="{LABELS - 10}" y="{middle:.1f}" text-anchor="end" fill="{theme["ink"]}"{weight}>{client}</text>'
            )
            out.append(bar(LABELS + 0.5, y + (ROW - 4 - BAR) / 2, ms * scale, theme["accent" if subject else "bar"]))
            out.append(
                f'<text x="{LABELS + ms * scale + 8:.1f}" y="{middle:.1f}" fill="{theme["ink" if subject else "quiet"]}"'
                f"{weight}>{ms:,.1f} ms</text>"
            )
            y += ROW
        y += GAP
    out.append("</svg>")
    return "\n".join(out) + "\n"


def alternative() -> str:
    parts = []
    for name, rows in TESTS:
        listed = ", ".join(f"{client} {ms:,.1f} ms" for client, ms in sorted(rows, key=lambda row: row[1]))
        parts.append(f"{name}: {listed}.")
    return "Median time of a confirmed tap, by test. " + " ".join(parts)


def main() -> None:
    here = Path(__file__).parent
    for name, theme in THEMES.items():
        (here / f"tap-times-{name}.svg").write_text(draw(theme), encoding="utf-8")
    print(alternative())


if __name__ == "__main__":
    main()
