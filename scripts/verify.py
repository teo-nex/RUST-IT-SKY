"""Recalculate public TodoMVC evidence without any model calls."""

import argparse
import csv
import json
from decimal import Decimal
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1] / "research/stock"


def load(name):
    with (ROOT / name).open(encoding="utf8") as f:
        return list(csv.DictReader(f))


def check():
    runs = load("runs.csv")
    calls = load("calls.csv")
    summary = json.loads((ROOT / "summary.json").read_bytes(), parse_float=Decimal)
    assert len(calls) == 62 and len(runs) == 9
    assert {r["run"] for r in runs} == {a + str(i) for a in "abc" for i in range(1, 4)}
    assert all(c["run"] in {r["run"] for r in runs} for c in calls)
    for r in runs:
        group = [c for c in calls if c["run"] == r["run"]]
        cost = Decimal(0)
        events = []
        for c in group:
            assert c["model"] == "codex/gpt-6.1-terra" and c["gateway_http"] == "200"
            i, k, o = int(c["input"]), int(c["cached"] or 0), int(c["output"])
            assert 0 <= k <= i <= 272000 and o >= 0
            price = (i - k + k * Decimal("0.05") + 5 * o) / 1000000
            assert price == Decimal(c["usd"])
            cost += price
            a, b = int(c["start_ms"]), int(c["end_ms"])
            assert a < b
            events.extend([(a, 1), (b, -1)])
        active = peak = 0
        for _, d in sorted(events):
            active += d
            peak = max(active, peak)
        assert active == 0 and peak == int(r["peak"])
        assert cost == Decimal(r["usd"]) and len(group) == int(r["model_calls"])
        for k in ("input", "cached", "output"):
            assert sum(int(c[k] or 0) for c in group) == int(r[k])
        assert int(r["wall_ms"]) == int(r["work_ms"]) + int(r["interruption_ms"])
    for arm in ("single", "plain", "swarm", "all"):
        rs = [r for r in runs if arm == "all" or r["arm"] == arm]
        s = summary[arm]
        for k in (
            "model_calls",
            "input",
            "cached",
            "output",
            "new_delegations",
            "work_ms",
            "wall_ms",
            "dispatch_ms",
            "usd",
        ):
            assert sum(Decimal(r[k]) for r in rs) == s[k], (arm, k)
        assert sum(r["ok"] == "True" for r in rs) == s["accepted"]
        assert sum(r["clippy"] == "True" for r in rs) == s["clippy_passed"]
        print(
            f"{arm:7} {s['accepted']} ports, {s['model_calls']} requests, ${s['usd']:.8f}"
        )
    return runs


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run without Python optimization")
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--replay", action="store_true")
    args = parser.parse_args()
    rows = check()
    if args.replay:
        from replay import replay

        replay(rows)
