"""Recompute all worker totals from individual request receipts. No provider access."""

import hashlib
import json
from math import isclose
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
DATA = ROOT / "evidence/app"
APP = ROOT / "apps/todomvc"


def hash_file(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def validate(rows):
    assert [(r["group"], r["label"]) for r in rows] == [
        (group, arm)
        for group, arms in (
            ("default", "a1 b1 c1 c2 b2 a2 codex"),
            ("wide", "a1 b1 b2 a2"),
        )
        for arm in arms.split()
    ]
    graph = json.loads((DATA / "graph.json").read_text())
    for name, digest in graph["sha256"].items():
        assert hash_file(APP / "original" / name) == digest
    for row in rows:
        if row["label"] == "codex":
            for k, v in row["core"].items():
                assert hash_file(DATA / "codex" / (k + ".rs")) == v
            continue
        s = row["summary"]
        assert (
            s["model"] == "codex/gpt-6.1-terra"
            and s["cache_hits"] == 0
            and not s["recovered"]
        )
        assert (
            s["meter"]["coverage_gaps"] == 0
            and len(row["calls"]) == s["meter"]["attempts"]
        )
        assert s["new_delegations"] == (1 if row["label"].startswith("a") else 4)
        assert not row["accepted"] or (
            s["integrated"] and s["passed"] == s["total"] == 4
        )
        if row["accepted"]:
            for name, digest in row["core"].items():
                assert row["sha256"][name + ".rs"] == digest
                if row["group"] == "default" and row["label"] == "b1":
                    assert hash_file(APP / "src" / (name + ".rs")) == digest
        for key in ["input_tokens", "cached_input_tokens", "output_tokens"]:
            assert (
                sum(c["usage"][key] or 0 for c in row["calls"])
                == s["reported_new_tokens"][key]
            )
        for c in row["calls"]:
            u = c["usage"]
            i, k, o = (
                u["input_tokens"],
                u["cached_input_tokens"] or 0,
                u["output_tokens"],
            )
            assert 0 <= k <= i <= 272000 and o >= 0 and c["start_ms"] <= c["end_ms"]
            assert isclose(c["api_usd_est"], (i - k + 0.05 * k + 5 * o) / 1e6)
        assert isclose(
            sum(c["api_usd_est"] for c in row["calls"]), s["meter"]["api_usd_est"]
        )


def aggregate(rows):
    calls = [c for r in rows for c in r["calls"]]
    i, k, o = (
        sum(c["usage"][key] or 0 for c in calls)
        for key in ("input_tokens", "cached_input_tokens", "output_tokens")
    )
    cost = round(sum(c["api_usd_est"] for c in calls), 9)
    ok = sum(r["accepted"] for r in rows)
    return {
        "n": len(rows),
        "accepted": ok,
        "wall_ms": sum(r["wall_ms"] for r in rows),
        "agents": sum(r["summary"]["new_delegations"] for r in rows),
        "calls": len(calls),
        "input": i,
        "cached": k,
        "output": o,
        "cache_pct_min": round(100 * k / i, 3),
        "missing_cache": sum(c["usage"]["cached_input_tokens"] is None for c in calls),
        "usd": cost,
        "usd_no_discount": (i + 5 * o) / 1e6,
        "usd_per_pass": round(cost / ok, 10) if ok else None,
        "peak": max(r["summary"]["meter"]["peak_in_flight_sky_requests"] for r in rows),
    }


def compute():
    rows = json.loads((DATA / "runs.json").read_text())
    validate(rows)
    workers = [r for r in rows if r["label"] != "codex"]
    output = {"all_terra": aggregate(workers)}
    for group, arms in (("default", "abc"), ("wide", "ab")):
        d = output[group] = {}
        for arm in arms:
            d[arm] = aggregate(
                [r for r in workers if r["group"] == group and r["label"][0] == arm]
            )
        solo = d["c" if group == "default" else "a"]
        parallel = d["b"]
        if solo["accepted"] == parallel["accepted"] == 2:
            d["relative_to"] = "serial" if group == "default" else "single"
            d["speedup"] = round(solo["wall_ms"] / parallel["wall_ms"], 4)
            for key in ["usd", "usd_no_discount", "wall_ms"]:
                d[key + "_change_pct"] = round(100 * (parallel[key] / solo[key] - 1), 3)
    return output


if __name__ == "__main__":
    print(json.dumps(compute(), indent=2))
