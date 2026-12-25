#!/usr/bin/env python3
"""Draws the chart of how many simulators fit that the repository's READMEs show.

Each bar is the memory of the Mac. It holds what was in use before the first simulator, then one
block for each simulator that fit, as wide as the median growth of the Mac's Memory Used for one.
The numbers are those of the table in docs/benchmarks.md (Slim simulators). Run it from the
checkout root after changing them:

    python3 Tools/SimulatorCapacity/chart.py

It writes `slim-light.svg` and `slim-dark.svg` beside this file for the English README, and
`slim-<language>-light.svg` and `-dark.svg` for each translated one, then prints the text
alternative for each image's `alt` attribute.
"""

from pathlib import Path

MAC_MB = 24 * 1024

# (runtime, [(kind, Memory Used before the first simulator, median growth for one, how many fit)])
RUNS = [
    ("iOS 26.3", [("full", 12791, 2689, 2), ("slim", 11473, 1653, 4)]),
    ("iOS 27.0", [("full", 10914, 8075, 1), ("slim", 8783, 4210, 2)]),
]

LANGUAGES = {
    "en": {
        "file": "",
        "full": "Full",
        "slim": "Slim",
        "before": "In use before",
        "fit": "{} fit",
        "each": "{:,} MB each",
        "scale": "24 GB of memory",
        "title": "iPhone 17 simulators running before macOS warned about memory",
        "alt": "{runtime}: {full} full or {slim} slim",
        "join": ". ",
        "colon": ". ",
        "end": ".",
    },
    "zh-CN": {
        "file": "-zh-CN",
        "full": "完整",
        "slim": "精简",
        "before": "启动前已占用",
        "fit": "{} 台",
        "each": "每台 {:,} MB",
        "scale": "24 GB 内存",
        "title": "macOS 发出内存警告前能运行的 iPhone 17 模拟器",
        "alt": "{runtime}：完整 {full} 台，精简 {slim} 台",
        "join": "；",
        "colon": "。",
        "end": "。",
    },
    "ja": {
        "file": "-ja",
        "full": "フル",
        "slim": "スリム",
        "before": "起動前の使用量",
        "fit": "{} 台",
        "each": "1 台 {:,} MB",
        "scale": "メモリ 24 GB",
        "title": "macOS がメモリ不足を警告するまでに動いた iPhone 17 シミュレータ",
        "alt": "{runtime}：フル {full} 台、スリム {slim} 台",
        "join": "。",
        "colon": "。",
        "end": "。",
    },
}

THEMES = {
    "light": {"ink": "#191919", "quiet": "#666666", "axis": "#c2c2c2", "free": "#f0f0f0", "before": "#d0d0d0", "full": "#7d7d7d", "slim": "#257de0"},
    "dark": {"ink": "#efefef", "quiet": "#9c9c9c", "axis": "#474747", "free": "#20242a", "before": "#444a52", "full": "#8b8b8b", "slim": "#338ced"},
}

WIDTH = 900
LABELS = 64
VALUES = 176
TITLE = 34
HEADING = 28
ROW = 46
BAR = 36
GAP = 18
SPACE = 2  # between blocks
FONT = 'system-ui, -apple-system, "Segoe UI", Helvetica, Arial, sans-serif'


def phone(x: float, y: float) -> str:
    """A small phone centred on a point."""
    return (
        f'<rect x="{x - 6.5:.1f}" y="{y - 12:.1f}" width="13" height="24" rx="3.5" fill="none" stroke="#fff" stroke-width="1.6"/>'
        f'<line x1="{x - 1.8:.1f}" x2="{x + 1.8:.1f}" y1="{y - 8.6:.1f}" y2="{y - 8.6:.1f}" stroke="#fff" stroke-width="1.6" stroke-linecap="round"/>'
    )


def draw(theme: dict, words: dict) -> str:
    room = WIDTH - LABELS - VALUES
    scale = room / MAC_MB
    height = TITLE + sum(HEADING + ROW * len(rows) for _, rows in RUNS) + GAP * (len(RUNS) - 1) + 24
    out = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" '
        f'height="{height}" font-family=\'{FONT}\' font-size="14" role="img">',
        f"<title>{words['title']}</title>",
        f'<text x="0" y="16" font-size="15" font-weight="600" fill="{theme["ink"]}">{words["title"]}</text>',
    ]
    y = float(TITLE)
    for runtime, rows in RUNS:
        out.append(f'<text x="0" y="{y + 16:.1f}" fill="{theme["quiet"]}">{runtime}</text>')
        y += HEADING
        for kind, before, growth, fit in rows:
            weight = ' font-weight="600"' if kind == "slim" else ""
            middle = y + BAR / 2
            out.append(f'<text x="0" y="{middle + 5:.1f}" fill="{theme["ink"]}"{weight}>{words[kind]}</text>')
            out.append(f'<rect x="{LABELS}" y="{y:.1f}" width="{room}" height="{BAR}" rx="4" fill="{theme["free"]}"/>')
            x = LABELS + before * scale
            out.append(f'<path d="M{x - SPACE:.1f} {y:.1f}H{LABELS + 4}a4 4 0 0 0 -4 4v{BAR - 8}a4 4 0 0 0 4 4H{x - SPACE:.1f}Z" fill="{theme["before"]}"/>')
            out.append(f'<text x="{LABELS + 12}" y="{middle + 5:.1f}" font-size="13" fill="{theme["ink"]}">{words["before"]}</text>')
            for _ in range(fit):
                wide = growth * scale
                out.append(f'<rect x="{x:.1f}" y="{y:.1f}" width="{wide - SPACE:.1f}" height="{BAR}" fill="{theme[kind]}"/>')
                out.append(phone(x + (wide - SPACE) / 2, middle))
                x += wide
            out.append(
                f'<text x="{LABELS + room + 14}" y="{middle + 5:.1f}" fill="{theme["ink"]}"{weight}>{words["fit"].format(fit)}'
                f'<tspan fill="{theme["quiet"]}" font-weight="400"> · {words["each"].format(growth)}</tspan></text>'
            )
            y += ROW
        y += GAP
    y -= GAP
    out.append(f'<line x1="{LABELS}" x2="{LABELS + room}" y1="{y:.1f}" y2="{y:.1f}" stroke="{theme["axis"]}"/>')
    out.append(f'<text x="{LABELS}" y="{y + 18:.1f}" font-size="13" fill="{theme["quiet"]}">0</text>')
    out.append(f'<text x="{LABELS + room}" y="{y + 18:.1f}" font-size="13" text-anchor="end" fill="{theme["quiet"]}">{words["scale"]}</text>')
    out.append("</svg>")
    return "\n".join(out) + "\n"


def alternative(words: dict) -> str:
    counts = [
        words["alt"].format(runtime=runtime, **{kind: fit for kind, _, _, fit in rows})
        for runtime, rows in RUNS
    ]
    return words["title"] + words["colon"] + words["join"].join(counts) + words["end"]


def main() -> None:
    here = Path(__file__).parent
    for language, words in LANGUAGES.items():
        for name, theme in THEMES.items():
            (here / f"slim{words['file']}-{name}.svg").write_text(draw(theme, words), encoding="utf-8")
        print(f"{language}: {alternative(words)}")


if __name__ == "__main__":
    main()
