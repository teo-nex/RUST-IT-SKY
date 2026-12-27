"""Reconcile local MCP receipts against Sky events, publish counters only."""

import argparse
import csv
import hashlib
import json
import math
from pathlib import Path

from report import concurrency, read, trace


def summarize(path, label, rows):
    raw = read(path)
    report = read(raw["report"])
    s = report["summary"]
    # JSON parsers can disagree on the last bit of the accumulated USD float.
    for key in ("api_usd_est", "priced_subtotal_usd"):
        actual, shown = s["meter"][key], raw["summary"]["meter"][key]
        if actual is not None:
            assert math.isclose(actual, shown, rel_tol=0, abs_tol=1e-14)
            raw["summary"]["meter"][key] = actual
    assert s == raw["summary"] and raw["status_checked"]
    assert s["local_modules_with_holdout"] == s["total"]
    plan = read(path.parent / "port/swarm.json")
    assert len(plan["jobs"]) == len(report["batches"]) == s["total"]
    counts = {
        k: s.get(k, 0)
        for k in (
            "total",
            "passed",
            "peak_dispatched",
            "new_delegations",
            "cache_hits",
            "recovered",
            "local_repairs",
            "local_translations",
            "elapsed_ms",
            "integrated",
        )
    }
    counts.update(
        tool_ms=raw.get("tool_ms"),
        prepare_ms=raw.get("prepare_ms"),
        status_checked=True,
        clippy_count=len(s["clippy"]) if s["clippy"] is not None else None,
        failed=[
            name for name, b in report["batches"].items() if b["state"] != "passed"
        ],
    )
    if s["integrated"]:
        assert len(report["candidate_sha256"]) >= s["total"]
        for file, digest in report["candidate_sha256"].items():
            assert (
                hashlib.sha256((Path(raw["candidate"]) / file).read_bytes()).hexdigest()
                == digest
            )
        counts["cases"] = s["passed"] * 2001
    else:
        assert not raw["candidate"]
    attempts = []
    for name, b in report["batches"].items():
        if b["state"] == "passed":
            assert b["stage"] == "verified" and b["local_contracts"] == 1
        if b["mode"] == "new" and "attempts" in b:
            calls = trace(label, name, b)
            assert len(calls) == len(b["attempts"])
            for c, stored in zip(calls, b["attempts"], strict=True):
                assert c["start_ms"] == stored["start_ms"] and c[
                    "end_ms"
                ] == stored.get("end_ms")
                attempts.append(
                    {
                        k: c[k]
                        for k in [
                            "run",
                            "job",
                            "attempt",
                            "start_ms",
                            "end_ms",
                            "ms",
                            "input",
                            "cached",
                            "output",
                            "reasoning",
                            "api_usd_est",
                        ]
                    }
                )
    m = s["meter"]
    assert len(attempts) == m["attempts"]
    if m["coverage_gaps"] == 0:
        assert abs(sum(a["api_usd_est"] for a in attempts) - m["api_usd_est"]) < 1e-8
        for key, source in (
            ("input_tokens", "input"),
            ("cached_input_tokens", "cached"),
            ("output_tokens", "output"),
        ):
            assert (
                sum(a[source] or 0 for a in attempts) == s["reported_new_tokens"][key]
            )
    peak, width = concurrency(
        (a["start_ms"], a["end_ms"]) for a in attempts if a["end_ms"]
    )
    assert peak == m["peak_in_flight_sky_requests"]
    latency = sorted(a["ms"] for a in attempts if a["ms"])
    counts.update(
        peak_sky=peak,
        ms_at_peak=width,
        attempts=len(attempts),
        tokens=s["reported_new_tokens"],
        cached_fraction_min=m["provider_cached_input_fraction_min"],
        missing_cache=m["cache_counter_missing_calls"],
        coverage_gaps=m["coverage_gaps"],
        usd=round(m["api_usd_est"], 9) if m["api_usd_est"] is not None else None,
        known_usd=round(m["priced_subtotal_usd"], 9),
        sky_succeeded=sum(
            v.get("sky_state") == "SUCCEEDED" for v in report["batches"].values()
        ),
    )
    if latency:
        counts["request_ms"] = {
            str(p): latency[math.ceil(p / 100 * len(latency)) - 1]
            for p in (50, 95, 100)
        }
    rows.extend(attempts)
    return counts


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base", type=Path)
    parser.add_argument("output", type=Path)
    args = parser.parse_args()
    base = args.base
    rows = []
    one = read(base / "one/live.json")
    collection = {
        "client_model": one["client"],
        "tools": one["tools"],
        "client_model_turns": 0,
        "worker": one["summary"]["model"],
        "sky": one["summary"]["sky"],
        "probes": read(base / "probes.json"),
    }
    runs = collection["runs"] = {}
    for name, folder in (
        ("smoke", "one"),
        ("disk_refusal", "n64"),
        ("raw64", "fresh64"),
        ("hints128", "fresh128"),
    ):
        path = base / folder
        runs[name] = summarize(path / "live.json", name, rows)
        stats = base / (folder + ".host")
        if stats.exists():
            samples = [json.loads(line) for line in stats.read_text().splitlines()]
            runs[name]["min_free_mib"] = min(x["disk_mib"] for x in samples)
            runs[name]["max_tree_rss_mib"] = round(
                max(x["rss_kib"] for x in samples) / 1024, 1
            )
        if folder.startswith("fresh"):
            runs[name + "_replay"] = summarize(
                path / "replay.json", name + "_replay", rows
            )
    for n in (64, 128):
        label = f"local{n}"
        runs[label] = summarize(base / f"clean{n}" / "local.json", label, rows)
        assert runs[label]["local_translations"] == n and runs[label]["cache_hits"] == 0
        assert runs[label]["attempts"] == 0 and runs[label]["clippy_count"] == 0
    collection["all_measured_calls"] = {
        "attempts": len(rows),
        "priced_subtotal_usd": round(sum(a["api_usd_est"] or 0 for a in rows), 9),
        "totals": {
            k: sum(a[k] or 0 for a in rows) for k in ("input", "output", "cached")
        },
        "missing_cache": sum(a["cached"] is None for a in rows),
    }
    args.output.mkdir(parents=True, exist_ok=True)
    (args.output / "summary.json").write_text(json.dumps(collection, indent=2) + "\n")
    with (args.output / "attempts.csv").open("w") as f:
        writer = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(sorted(rows, key=lambda a: a["start_ms"]))


if __name__ == "__main__":
    main()
