"""Generate the study graphic directly from exported trial receipts."""

from html import escape
from pathlib import Path

from paired import read
from paired_score import summarize, total, validate

BASE = Path(__file__).resolve().parents[1] / "research/paired"
LABELS = [
    "ARM64 · A",
    "ARM64 · B",
    "Смешанная · A",
    "Смешанная · B",
    "Массивы",
    "Строки",
    "Платежи",
    "Выражения",
    "Маршруты",
    "Бронирование",
]
INK, MUTED, BLUE, GREEN = "#162a3d", "#53687a", "#3759bf", "#007959"


def render(pairs):
    parts = [
        '<svg xmlns="http://www.w3.org/2000/svg" width="1200" height="1200" viewBox="0 0 1200 1200">',
        "<title>Стоимость API и время переноса на Rust</title>",
        '<rect width="1200" height="1200" fill="#ffffff"/>',
        '<g font-family="Arial, Helvetica, sans-serif">',
    ]

    def label(x, y, s, size=18, color=INK, bold=False, end=False):
        weight = 700 if bold else 400
        align = "end" if end else "start"
        parts.append(
            f'<text x="{x}" y="{y}" text-anchor="{align}" font-size="{size}" fill="{color}" font-weight="{weight}">{escape(str(s))}</text>'
        )

    def bar(x, y, w, h, fill):
        parts.append(
            f'<rect x="{x}" y="{y}" width="{w:.3f}" height="{h}" rx="3" fill="{fill}"/>'
        )

    def decimal(v, digits):
        return f"{v:.{digits}f}".replace(".", ",")

    label(
        44,
        46,
        "RUST IT SKY     /     10 ПАРНЫХ ЗАПУСКОВ     /     72 МОДУЛЯ",
        16,
        MUTED,
        True,
    )
    label(44, 100, "Сколько стоит перенос на Rust и сколько он длится", 38, INK, True)
    summary = summarize(pairs)["all"]
    for x, arm, name, color in [
        (45, "solo", "Astra", BLUE),
        (385, "swarm", "Astra + Sky", GREEN),
    ]:
        bar(x, 131, 28, 12, color)
        a = summary[arm]
        label(
            x + 38, 144, f"{name}   ·   принято {a['accepted']} из 10", 19, color, True
        )
    if any(summary[k]["accepted"] < 10 for k in ("solo", "swarm")):
        label(1156, 144, "×   библиотека не прошла проверку", 16, MUTED, end=True)
    label(44, 196, "Задача", 20, INK, True)
    label(252, 196, "API на попытку, центы США", 20, INK, True)
    label(727, 196, "Время до результата, секунды", 20, INK, True)
    groups = [[total([p[arm]]) for arm in ("solo", "swarm")] for p in pairs]
    for i, (name, group) in enumerate(zip(LABELS, groups, strict=True)):
        y = 215 + 65 * i
        if not i % 2:
            bar(27, y, 1146, 65, "#f1f5f8")
        label(44, y + 39, name, 19, INK, True)
        for key, x, scale, digits in [("usd", 252, 100, 3), ("wall_ms", 727, 0.001, 2)]:
            largest = max(r[key] for g in groups for r in g)
            for j, (r, color) in enumerate(zip(group, (BLUE, GREEN), strict=True)):
                top = y + 15 + j * 23
                bar(x, top, 315 * r[key] / largest, 12, color)
                number = decimal(r[key] * scale, digits)
                if not r["accepted"]:
                    number += " ×"
                label(x + 429, top + 12, number, 17, color, True, True)
    label(
        44,
        1118,
        "Длины полос пропорциональны значениям внутри столбца. Обе шкалы начинаются с нуля.",
        17,
        MUTED,
    )
    label(
        44,
        1151,
        "Тарифы API Standard. Включены оркестратор, воркеры и ожидание. Подготовка общей очереди исключена.",
        17,
        MUTED,
    )
    bar(27, 892, 1146, 175, "#142b40")
    white = "#ffffff"
    muted = "#c0d3e2"
    for x, arm, name in [(50, "solo", "Astra"), (415, "swarm", "Astra + Sky")]:
        r = summary[arm]
        label(x, 936, name, 21, muted, True)
        label(x, 981, f"${decimal(r['usd'], 5)}", 34, white, True)
        label(x, 1030, decimal(r["wall_ms"] / 1000, 2) + " с суммарно", 20, white)
    label(780, 936, "Экономия на API", 21, muted, True)
    label(780, 981, decimal(summary["usd_saving_pct"], 1) + "%", 34, "#6af1bd", True)
    ratio = summary["swarm"]["wall_ms"] / summary["solo"]["wall_ms"]
    label(780, 1030, "По времени в " + decimal(ratio, 2) + " раза дольше", 20, white)
    parts.append("</g></svg>")
    return "\n".join(parts) + "\n"


if __name__ == "__main__":
    pairs = read(BASE / "receipts.json")
    validate(pairs, read(BASE / "panel.json"))
    (BASE / "comparison.svg").write_text(render(pairs))
