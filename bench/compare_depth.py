"""Recompute costs and matched comparisons from the portable study evidence."""

import csv
import json
import sys
from decimal import Decimal as D
from itertools import product
from pathlib import Path

STAGES = ("first", "middle", "last")
ARMS = ("a1", "b1", "b2", "a2")
COUNTERS = (
    "new",
    "attempts",
    "input",
    "cached",
    "output",
    "missing_cache",
    "elapsed_ms",
    "local_hits",
    "passed",
)


def require(truth, where):
    if not truth:
        raise ValueError(where)


def load(folder):
    with (folder / "attempts.csv").open() as f:
        calls = list(csv.DictReader(f))
    with (folder / "jobs.csv").open() as f:
        jobs = list(csv.DictReader(f))
    raw = json.loads((folder / "runs.json").read_text())
    runs = {r["label"]: r for r in raw}
    expected = {f"{s}_{a}" for s in STAGES for a in ARMS}
    require(len(raw) == len(expected) and set(runs) == expected, "wrong study arms")
    require(all(row["run"] in expected for row in calls + jobs), "orphan record")
    require(
        len({(r["run"], r["job"], r["attempt"]) for r in calls}) == len(calls),
        "duplicate request",
    )
    require(len(jobs) == 12 * len(expected), "wrong job count")
    for label, r in runs.items():
        stage, arm = label.split("_")
        cap = 4 if arm.startswith("b") else {"first": 12, "middle": 8, "last": 4}[stage]
        require(
            r["pack"] == 1
            and r["deps"] == ("api" if arm.startswith("b") else "full")
            and r["new"] <= cap,
            label,
        )
        items = {j["job"]: j for j in jobs if j["run"] == label}
        require(all(c["job"] in items for c in calls if c["run"] == label), label)
        require(
            len(items) == 12
            and sum(j["mode"] == "new" for j in items.values()) == r["new"],
            label,
        )
        require(
            r["passed"] == sum(j["state"] == "passed" for j in items.values()), label
        )
        if r["ok"]:
            require(r["passed"] == r["local_contracts"] == r["total"] == 12, label)
        part = [c for c in calls if c["run"] == label]
        require(
            len(part) == r["attempts"]
            and sum(bool(c["http"]) for c in part) == r["gateway_matches"],
            label,
        )
        require(all(c["start_ms"] and c["end_ms"] and c["ms"] for c in part), label)
        for k, j in items.items():
            n = sum(c["job"] == k for c in part)
            require(
                n == int(j["attempts"]) and (n > 0) == (j["mode"] == "new"), (label, k)
            )
        for c in part:
            i, k, o = int(c["input"]), int(c["cached"] or 0), int(c["output"])
            require(
                0 <= k <= i <= 272000 and o >= 0 and c["http"] in ("", "200"), label
            )
            require(
                D(c["api_usd_est"]) == (i - k + D("0.05") * k + 5 * o) / 10**6, label
            )
        for k in ("input", "cached", "output"):
            require(sum(int(c[k] or 0) for c in part) == r[k], (label, k))
        require(sum(not c["cached"] for c in part) == r["missing_cache"], label)
        require(
            sum(D(c["api_usd_est"]) for c in part) == D(str(r["api_usd_est"])), label
        )
    return runs


def total(rows):
    x = {k: sum(r[k] for r in rows) for k in COUNTERS}
    x["n"] = len(rows)
    x["ok"] = sum(r["ok"] for r in rows)
    x["usd"] = round(sum(r["api_usd_est"] for r in rows), 9)
    x["usd_no_discount"] = (x["input"] + 5 * x["output"]) / 1e6
    x["cache_pct_min"] = (
        round(100 * x["cached"] / x["input"], 3) if x["input"] else None
    )
    x["usd_per_success"] = round(x["usd"] / x["ok"], 10) if x["ok"] else None
    return x


def savings(full, api):
    return {
        k: round((1 - api[k] / full[k]) * 100, 3)
        if full[k] and api[k] is not None
        else None
        for k in [
            "new",
            "attempts",
            "input",
            "output",
            "elapsed_ms",
            "usd",
            "usd_no_discount",
            "usd_per_success",
        ]
    }


def compare(folder):
    runs = load(folder)
    out = {"all": total(list(runs.values())), "stages": {}}
    for section in [*STAGES, "combined"]:
        labels = [
            [f"{s}_a{i}", f"{s}_b{i}"]
            for s in STAGES
            for i in [1, 2]
            if section in (s, "combined")
        ]
        pairs = [[a, b] for a, b in labels if runs[a]["ok"] and runs[b]["ok"]]
        row = {
            "complete_pairs": pairs,
            "excluded_pairs": [pair for pair in labels if pair not in pairs],
        }
        for key, group in [("paired", pairs), ("all_attempts", labels)]:
            full = total([runs[a] for a, _ in group])
            api = total([runs[b] for _, b in group])
            row[key] = {
                "full": full,
                "api": api,
                "savings_pct": savings(full, api)
                if key == "paired"
                else {"usd_per_success": savings(full, api)["usd_per_success"]},
            }
        out["stages"][section] = row
    # Post hoc sensitivity to the unbalanced number of completed pairs.
    # Enumerate every selection with one complete pair from each position.
    options = [out["stages"][s]["complete_pairs"] for s in STAGES]
    balanced = []
    for choice in product(*options):
        full, api = (total([runs[pair[i]] for pair in choice]) for i in (0, 1))
        balanced.append(
            {
                "pairs": list(choice),
                "full_usd": full["usd"],
                "api_usd": api["usd"],
                "savings_pct": savings(full, api)["usd"],
            }
        )
    out["balanced_sensitivity"] = balanced
    return out


if __name__ == "__main__":
    print(json.dumps(compare(Path(sys.argv[1])), indent=2))
