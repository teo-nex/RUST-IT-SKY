"""Time lines for all nine recorded ports. Uses only the public study bundle."""

import math
from html import escape

from stock import IDS, RESEARCH
from stock_score import read, rowsummary

INK = "#142b3b"
MUTED = "#466073"
PAPER = "#f8faf9"
STYLES = {
    "a": ("Один Sky", "#6554ae"),
    "b": ("Sky × 4", "#126990"),
    "c": ("RUST IT SKY × 4", "#007557"),
}


def draw(rows):
    svg = [
        '<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1280 1000" width="1280" height="1000" role="img" aria-labelledby="title desc">',
        '<title id="title">Перенос ядра TodoMVC на Rust</title><desc id="desc">Девять прогонов, длительности запросов, время до выдачи кода и проверки, стоимость Terra и результаты Clippy.</desc>',
    ]

    def rect(x, y, w, h, c, r=0):
        svg.append(
            f'<rect x="{x:.2f}" y="{y}" width="{w:.2f}" height="{h}" rx="{r}" fill="{c}"/>'
        )

    def label(x, y, text, size=18, color=INK, bold=False, right=False):
        anchor = "end" if right else "start"
        weight = 700 if bold else 400
        svg.append(
            f'<text x="{x:.2f}" y="{y}" font-family="Arial, sans-serif" font-size="{size}" font-weight="{weight}" text-anchor="{anchor}" fill="{color}">{escape(text)}</text>'
        )

    def number(v, digits=1):
        return f"{v:.{digits}f}".replace(".", ",")

    rect(0, 0, 1280, 1000, PAPER)
    label(48, 48, "RUST IT SKY    /    28 ДЕКАБРЯ 2026", 17, "#007557", True)
    label(48, 99, "Сколько занял перенос ядра TodoMVC на Rust", 38, INK, True)
    label(
        48,
        137,
        "Один набор JS-фрагментов, четыре модуля, три повтора. Все запросы Terra показаны в масштабе.",
        20,
        MUTED,
    )
    start = 257
    width = 428
    duration = max(
        max(c["end_ms"] for c in r["calls"]) - min(c["start_ms"] for c in r["calls"])
        for r in rows
    )
    tick = max(5, math.ceil(duration / 5000))
    limit = tick * 5000
    for x, text in [(48, "Режим"), (start, "Запросы Terra, с")]:
        label(x, 195, text, 17, MUTED, True)
    for x, text in [
        (820, "Выдача, с"),
        (956, "Итого, с"),
        (1116, "USD ≈"),
        (1226, "Clippy"),
    ]:
        label(x, 195, text, 17, MUTED, True, True)
    for i in range(6):
        x = start + i * width / 5
        label(x - 4, 222, str(i * tick), 15, MUTED)
    for a, (title, color) in STYLES.items():
        group = sorted((r for r in rows if r["name"][0] == a), key=lambda r: r["name"])
        y0 = 236 + 206 * list(STYLES).index(a)
        rect(36, y0, 1207, 192, "#ffffff", 12)
        for i in range(6):
            rect(start + width * i / 5, y0, 1, 192, "#dce5e9")
        for j, row in enumerate(group):
            data = rowsummary(row)
            y = y0 + 32 + j * 64
            label(52, y + 6, title, 18, color, True)
            label(226, y + 6, row["name"].upper(), 16, MUTED, False, True)
            first = min(c["start_ms"] for c in row["calls"])
            for c in row["calls"]:
                lane = 0 if a == "a" else IDS.index(c["job"])
                x = start + width * (c["start_ms"] - first) / limit
                w = width * (c["end_ms"] - c["start_ms"]) / limit
                rect(
                    x,
                    y - 8 if a == "a" else y - 19 + lane * 10,
                    max(w - 1, 1),
                    16 if a == "a" else 8,
                    color,
                    2,
                )
            total = number(data["wall_ms"] / 1000) + (
                "*" if data["interruption_ms"] else ""
            )
            price = number(data["usd"], 5) if data["usd"] is not None else "н/д"
            for x, v in [
                (820, number(data["dispatch_ms"] / 1000)),
                (956, total),
                (1116, price),
            ]:
                label(x, y + 7, v, 21, INK, True, True)
            label(
                1226,
                y + 6,
                str(len(row["independent"]["diagnostics"]))
                if data["clippy"] is not None
                else "н/д",
                17,
                "#007557" if data["clippy"] else "#974719",
                True,
                True,
            )
    label(
        48,
        882,
        "Дорожки идут от первого запроса. У параллельных прогонов сверху вниз — bulk, footer, route и write.",
        18,
        MUTED,
    )
    label(
        48,
        914,
        "Выдача включает старт процессов. Итого включает внешние тесты и отмеченные звёздочкой паузы сборщика.",
        18,
        MUTED,
    )
    label(
        48,
        946,
        "Цены по тарифу Terra Standard. Пропущенный счётчик кеша принят за ноль.",
        18,
        MUTED,
    )
    label(
        48,
        977,
        "Последняя колонка показывает число замечаний Clippy. Все проверки поведения и цены есть в runs.csv.",
        17,
        MUTED,
    )
    svg.append("</svg>")
    return "\n".join(svg) + "\n"


if __name__ == "__main__":
    (RESEARCH / "comparison.svg").write_text(draw(read(RESEARCH / "receipts.json")))
