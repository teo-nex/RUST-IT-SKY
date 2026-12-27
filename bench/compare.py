"""Reproduce the v0.3 paired study, including partial runs and repairs."""

import csv
import json
import sys
from math import isclose
from pathlib import Path

GROUPS = {
    "full_initial": ["a1", "a2"],
    "api_initial": ["b1", "b1local", "b1finish", "b2"],
    "full_update": ["update_a1", "update_a2"],
    "api_update": ["update_b1", "update_b2"],
}


def summarize(folder):
    runs = {r["label"]: r for r in json.loads((folder / "runs.json").read_text())}
    with (folder / "attempts.csv").open() as f:
        calls = list(csv.DictReader(f))
    with (folder / "jobs.csv").open() as f:
        jobs = list(csv.DictReader(f))
    if {r["label"] for r in runs.values() if r["new"]} - {
        x for group in GROUPS.values() for x in group
    }:
        raise ValueError("unaccounted paid run")
    for label, r in runs.items():
        subset = [c for c in calls if c["run"] == label]
        if (
            len(subset) != r["attempts"]
            or r["gateway_matches"] != len(subset)
            or any(c["http"] != "200" for c in subset)
        ):
            raise ValueError(label)
        for key in ["input", "cached", "output"]:
            if sum(int(c[key] or 0) for c in subset) != r[key]:
                raise ValueError((label, key))
        if not isclose(
            sum(float(c["api_usd_est"]) for c in subset), r["api_usd_est"], abs_tol=1e-9
        ):
            raise ValueError((label, "cost"))
    for mode in ("full", "api"):
        expected = {"lex"} if mode == "api" else {"lex", "postfix", "evaluate"}
        for label in GROUPS[mode + "_update"]:
            if {
                r["job"] for r in jobs if r["run"] == label and r["mode"] == "new"
            } != expected:
                raise ValueError((label, "unexpected cache invalidation"))
    result = {}
    for group, labels in GROUPS.items():
        rows = [runs[k] for k in labels]
        if (
            sum(
                r["ok"] and r["passed"] == 12 and r["local_contracts"] == 12
                for r in rows
            )
            != 2
        ):
            raise ValueError(group)
        totals = {
            k: sum(r[k] for r in rows)
            for k in (
                "new",
                "attempts",
                "input",
                "cached",
                "missing_cache",
                "output",
                "elapsed_ms",
                "api_usd_est",
            )
        }
        totals["api_usd_est"] = round(totals["api_usd_est"], 9)
        totals["cache_fraction_min"] = totals["cached"] / totals["input"]
        totals["uncached_api_usd"] = (totals["input"] + 5 * totals["output"]) / 1e6
        totals["usd_per_complete_library"] = round(totals["api_usd_est"] / 2, 10)
        totals["scope_bytes"] = sum(
            int(row["input_bytes"])
            for row in jobs
            if row["run"] in labels and row["mode"] == "new"
        )
        result[group] = totals
    for stage in ["initial", "update"]:
        full, api = result["full_" + stage], result["api_" + stage]
        result[stage + "_savings_pct"] = {
            k: round((1 - api[k] / full[k]) * 100, 2)
            for k in [
                "attempts",
                "new",
                "input",
                "output",
                "elapsed_ms",
                "api_usd_est",
                "uncached_api_usd",
                "scope_bytes",
            ]
        }
    return result


if __name__ == "__main__":
    print(json.dumps(summarize(Path(sys.argv[1])), indent=2))
