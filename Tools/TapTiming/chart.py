#!/usr/bin/env python3
"""Draws the chart of confirmed-tap medians that the repository's READMEs show.

Each test gets its own group of bars, and a client appears only in the tests it was measured in,
so the chart has no empty cells. All groups share one scale. After each client's time the chart
says how many times slower or faster than the subject it was in that test. Run it from the
checkout root after changing the numbers below:

    python3 Tools/TapTiming/chart.py

It writes `tap-times-light.svg` and `tap-times-dark.svg` beside this file for the English README,
and `tap-times-<language>-light.svg` and `-dark.svg` for each translated one, then prints the text
alternative for each image's `alt` attribute.
"""

from pathlib import Path

# The client the chart is about. Its bars take the accent colour.
SUBJECT = "Tether MCP (3018d1d3)"

# Median in milliseconds of 20 warm actions, all from one run. WebDriverAgent and Appium ran with
# zero idle and animation waits. XcodeBuildMCP has no lookup by identifier, so its ID time includes
# a read of the screen; on a ref it used `touch` with a 40 ms hold; it has no tap at a point.
TESTS = [
    (
        "ID + new label",
        [
            ("Tether MCP (3018d1d3)", 162.5),
            ("WebDriverAgent 17.3.2", 366.4),
            ("Appium 4.1.0", 375.4),
            ("XcodeBuildMCP 2.7.0", 1758.3),
        ],
    ),
    (
        "Ref + updated screen",
        [
            ("Tether MCP (3018d1d3)", 227.9),
            ("WebDriverAgent 17.3.2", 417.8),
            ("Appium 4.1.0", 418.8),
            ("XcodeBuildMCP 2.7.0", 1427.5),
        ],
    ),
    (
        "Coordinates + updated screen",
        [
            ("Tether MCP (3018d1d3)", 215.9),
            ("WebDriverAgent 17.3.2", 427.6),
            ("Appium 4.1.0", 439.3),
        ],
    ),
]

# The words of the chart in each README's language. Client names stay as they are.
LANGUAGES = {
    "en": {
        "file": "",
        "tests": {name: name for name, _ in TESTS},
        "unit": "ms",
        "slower": "{:.1f}× slower",
        "faster": "{:.1f}× faster",
        "same": "the same",
        "title": "Median time of a confirmed tap, by client and test",
        "intro": "Median time of a confirmed tap, by test.",
        "test": "{name}: {rows}.",
        "note": " ({})",
        "join": ", ",
        "sentences": " ",
    },
    "zh-CN": {
        "file": "-zh-CN",
        "tests": {
            "ID + new label": "ID 点击并确认新标签",
            "Ref + updated screen": "元素引用点击并读取新界面",
            "Coordinates + updated screen": "坐标点击并读取新界面",
        },
        "unit": "毫秒",
        "slower": "慢 {:.1f} 倍",
        "faster": "快 {:.1f} 倍",
        "same": "相同",
        "title": "确认一次点击的中位耗时，按客户端和测试划分",
        "intro": "确认一次点击的中位耗时，按测试划分。",
        "test": "{name}：{rows}。",
        "note": "（{}）",
        "join": "，",
        "sentences": "",
    },
    "ja": {
        "file": "-ja",
        "tests": {
            "ID + new label": "ID 指定とラベル確認",
            "Ref + updated screen": "参照指定と画面取得",
            "Coordinates + updated screen": "座標指定と画面取得",
        },
        "unit": "ミリ秒",
        "slower": "{:.1f} 倍遅い",
        "faster": "{:.1f} 倍速い",
        "same": "同じ",
        "title": "確認済みタップ 1 回の所要時間の中央値（クライアント別、テスト別）",
        "intro": "確認済みタップ 1 回の所要時間の中央値（テスト別）。",
        "test": "{name}：{rows}。",
        "note": "（{}）",
        "join": "、",
        "sentences": "",
    },
}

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
VALUES = 196  # room right of the longest bar for its number and its comparison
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


def comparison(ms: float, subject: float, words: dict) -> str:
    """How a client's time compares with the subject's in the same test, in words."""
    slower = ms / subject
    if round(slower, 1) == 1.0:
        return words["same"]
    if slower > 1:
        return words["slower"].format(slower)
    return words["faster"].format(subject / ms)


def draw(theme: dict, words: dict) -> str:
    longest = max(ms for _, rows in TESTS for _, ms in rows)
    scale = (WIDTH - LABELS - VALUES) / longest
    height = sum(HEADING + ROW * len(rows) for _, rows in TESTS) + GAP * (len(TESTS) - 1)
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" '
        f'height="{height}" font-family=\'{FONT}\' font-size="13" role="img">',
        f"<title>{words['title']}</title>",
    ]
    y = 0.0
    for name, rows in TESTS:
        out.append(f'<text x="0" y="{y + 15:.1f}" font-size="14" font-weight="600" fill="{theme["ink"]}">{words["tests"][name]}</text>')
        y += HEADING
        out.append(
            f'<line x1="{LABELS}" x2="{LABELS}" y1="{y - 2:.1f}" y2="{y + ROW * len(rows) - 2:.1f}" '
            f'stroke="{theme["axis"]}" stroke-width="1"/>'
        )
        base = dict(rows)[SUBJECT]
        for client, ms in sorted(rows, key=lambda row: row[1]):
            subject = client == SUBJECT
            note = "" if subject else f'<tspan fill="{theme["quiet"]}"> · {comparison(ms, base, words)}</tspan>'
            weight = ' font-weight="600"' if subject else ""
            middle = y + (ROW - 4) / 2 + 4.5
            out.append(
                f'<text x="{LABELS - 10}" y="{middle:.1f}" text-anchor="end" fill="{theme["ink"]}"{weight}>{client}</text>'
            )
            out.append(bar(LABELS + 0.5, y + (ROW - 4 - BAR) / 2, ms * scale, theme["accent" if subject else "bar"]))
            out.append(
                f'<text x="{LABELS + ms * scale + 8:.1f}" y="{middle:.1f}" fill="{theme["ink"]}"'
                f"{weight}>{ms:,.1f} {words['unit']}{note}</text>"
            )
            y += ROW
        y += GAP
    out.append("</svg>")
    return "\n".join(out) + "\n"


def alternative(words: dict) -> str:
    parts = []
    for name, rows in TESTS:
        base = dict(rows)[SUBJECT]
        listed = words["join"].join(
            f"{client} {ms:,.1f} {words['unit']}"
            + ("" if client == SUBJECT else words["note"].format(comparison(ms, base, words)))
            for client, ms in sorted(rows, key=lambda row: row[1])
        )
        parts.append(words["test"].format(name=words["tests"][name], rows=listed))
    return words["sentences"].join([words["intro"], *parts])


def main() -> None:
    here = Path(__file__).parent
    for language, words in LANGUAGES.items():
        for name, theme in THEMES.items():
            path = here / f"tap-times{words['file']}-{name}.svg"
            path.write_text(draw(theme, words), encoding="utf-8")
        print(f"{language}: {alternative(words)}")


if __name__ == "__main__":
    main()
