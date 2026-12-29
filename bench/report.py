"""Reconcile local Sky traces and, optionally, the read-only OmniRoute token ledger.
Input is a set of trusted local run logs. No prompts, keys, or completions are exported.
"""

import argparse
import csv
import datetime as dt
import itertools
import json
import sqlite3
from collections import Counter
from pathlib import Path


class PublicRefs:
    """Assign one opaque reference per local path within a report."""

    def __init__(self):
        self.ids = {"job": {}, "run": {}}

    def ref(self, kind, value):
        if not value:
            return value
        ids = self.ids[kind]
        return ids.setdefault(value, f"{kind}-{len(ids) + 1:04d}")

    def redact(self, stats, jobs, calls):
        for row in stats:
            row["run"] = self.ref("run", row["run"])
        for rows in (jobs, calls):
            for row in rows:
                row["evidence"] = self.ref("job", row["evidence"])


def read(path):
    return json.loads(Path(path).read_bytes())


def concurrency(intervals):
    events = sorted(
        (t, delta) for a, b in intervals if a < b for t, delta in ((a, 1), (b, -1))
    )
    live = peak = width = 0
    for (t, change), (end, _) in itertools.pairwise(events):
        live += change
        if live > peak:
            peak, width = live, 0
        if live == peak:
            width += end - t
    return peak, width


def dollars(u):
    i, o = u.get("input_tokens"), u.get("output_tokens")
    c = u.get("cached_input_tokens") or 0
    if (
        i is None
        or o is None
        or not 0 <= c <= i
        or any(
            u.get(k)
            for k in (
                "cache_write_tokens",
                "cache_write_30m_tokens",
                "cache_write_12h_tokens",
            )
        )
    ):
        return None
    return round(
        ((i - c + 0.05 * c) * (2 if i > 272000 else 1) + o * (7.5 if i > 272000 else 5))
        / 1e6,
        9,
    )


def trace(label, name, batch):
    final = read(Path(batch["evidence"]) / "FINAL.json")["result"]
    assert final["model"] == "codex/gpt-6.1-terra"
    calls = []
    for line in (Path(final["artifacts"]) / "events.jsonl").read_text().splitlines():
        e = json.loads(line)
        if e["event"] == "model_request":
            assert e["model"] == final["model"]
            calls.append(
                {
                    "run": label,
                    "job": name,
                    "request_id": batch["request_id"],
                    "evidence": batch["evidence"],
                    "attempt": len(calls) + 1,
                    "start_ms": e["ts_ms"],
                    "end_ms": None,
                    "ms": None,
                    "provider_ms": None,
                    "provider_end_ms": None,
                    "http": None,
                    "input": None,
                    "cached": None,
                    "output": None,
                    "reasoning": None,
                    "api_usd_est": None,
                }
            )
        if e["event"] == "model_response":
            u = e.get("usage") or {}
            calls[-1].update(
                end_ms=e["ts_ms"],
                ms=e["elapsed_ms"],
                input=u.get("input_tokens"),
                cached=u.get("cached_input_tokens"),
                output=u.get("output_tokens"),
                reasoning=u.get("reasoning_tokens"),
                api_usd_est=dollars(u),
            )
    return calls


def match(calls, db):
    def utc(ms):
        return (
            dt.datetime.fromtimestamp(ms / 1000, dt.UTC)
            .isoformat(timespec="milliseconds")
            .replace("+00:00", "Z")
        )

    if not calls:
        return
    q = """SELECT timestamp,duration,status,tokens_in,tokens_out,tokens_cache_read
         FROM call_logs WHERE provider='codex' AND model='gpt-6.1-terra'
         AND requested_model='codex/gpt-6.1-terra' AND timestamp between ? and ?"""
    low = min(c["start_ms"] for c in calls)
    high = max((c["end_ms"] or c["start_ms"]) for c in calls)
    rows = [
        (round(dt.datetime.fromisoformat(t).timestamp() * 1000), d, s, i, o, k)
        for t, d, s, i, o, k in db.execute(q, (utc(low - 100), utc(high + 100)))
    ]
    for c in sorted(calls, key=lambda x: x["end_ms"] or 0):
        valid = [
            x
            for x in rows
            if x[3:] == (c["input"], c["output"], c["cached"])
            and c["end_ms"]
            and abs(c["end_ms"] - x[0]) < 500
            and x[0] - x[1] >= c["start_ms"] - 100
        ]
        if len(valid) != 1:
            continue
        row = valid[0]
        rows.remove(row)
        c.update(provider_ms=row[1], provider_end_ms=row[0], http=row[2])


def measure(label, path, db):
    line = next(x for x in path.read_text().splitlines() if x.startswith("run "))
    report = read(Path(line[4:]) / "report.json")
    s = report["summary"]
    calls = []
    jobs = []
    for k, b in report["batches"].items():
        fresh = b.get("mode") == "new"
        items = trace(label, k, b) if fresh and "evidence" in b else []
        calls += items
        jobs.append(
            {
                "run": label,
                "job": k,
                "state": b["state"],
                "mode": b.get("mode"),
                "ms": b.get("ms"),
                "modules": len(b["ids"]),
                "attempts": len(items),
                "local_tests": b.get("local_contracts"),
                "input_bytes": b.get("input_bytes"),
                "stage": b.get("stage"),
                "repairs": " | ".join(b.get("clippy_fixes", [])),
                "direct_api": ",".join(b.get("direct_interfaces", [])),
                "rust_sha256": b.get("sha256", {}).get(k),
                "candidate_sha256": report.get("candidate_sha256", {}).get(k + ".rs"),
                "request_id": b.get("request_id"),
                "evidence": b.get("evidence"),
            }
        )
    if db is not None:
        match(calls, db)
    sky_peak, sky_width = concurrency(
        [(c["start_ms"], c["end_ms"]) for c in calls if c["end_ms"]]
    )
    matched = [c for c in calls if c["http"] is not None]
    gateway_peak, width = concurrency(
        [
            (c["provider_end_ms"] - c["provider_ms"], c["provider_end_ms"])
            for c in matched
        ]
    )
    i, o, k = (sum(c[key] or 0 for c in calls) for key in ("input", "output", "cached"))
    coverage = (
        all(j["attempts"] for j in jobs if j["mode"] == "new")
        and len(calls) == s["observed_new_attempts"]
        and s["usage_incomplete"] == 0
        and all(c["api_usd_est"] is not None for c in calls)
        and [i, o, k]
        == [
            s["reported_new_tokens"][x]
            for x in ("input_tokens", "output_tokens", "cached_input_tokens")
        ]
    )
    cost = round(sum(c["api_usd_est"] or 0 for c in calls), 9) if coverage else None
    summary = {
        "label": label,
        "run": line[4:],
        "ok": s["integrated"],
        "passed": s["passed"],
        "total": s["total"],
        "elapsed_ms": s["elapsed_ms"],
        "pack": s["pack"],
        "deps": s.get("deps", "full"),
        "new": s["new_delegations"],
        "local_hits": s["cache_hits"],
        "attempts": len(calls),
        "input": i,
        "output": o,
        "cached": k,
        "missing_cache": sum(c["cached"] is None for c in calls),
        "cache_fraction_min": k / i if i else None,
        "api_usd_est": cost,
        "sky_peak": sky_peak,
        "sky_peak_ms": sky_width,
        "gateway_matches": len(matched),
        "gateway_peak": gateway_peak,
        "gateway_peak_ms": width,
        "http": dict(Counter(c["http"] for c in matched)),
        "clippy": s.get("clippy"),
        "formatted": s.get("formatted_modules"),
        "clippy_fixes": s.get("clippy_fixes"),
        "final_fixes": s.get("final_fixes"),
        "formatted_harness": s.get("formatted_harness_files"),
        "local_contracts": sum(j["local_tests"] or 0 for j in jobs),
    }
    return summary, jobs, calls


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("logs", nargs="+", metavar="NAME=log")
    parser.add_argument("--out", required=True, type=Path)
    parser.add_argument("--gateway", type=Path)
    parser.add_argument(
        "--portable", action="store_true", help="Exclude local paths and worker IDs"
    )
    args = parser.parse_args()
    db = (
        sqlite3.connect(args.gateway.resolve().as_uri() + "?mode=ro", uri=True)
        if args.gateway
        else None
    )
    stats = []
    jobs = []
    calls = []
    for item in args.logs:
        label, log = item.split("=", 1)
        if not label.isidentifier() or any(x["label"] == label for x in stats):
            parser.error("invalid or duplicate label")
        data, j, c = measure(label, Path(log), db)
        stats.append(data)
        jobs.extend(j)
        calls.extend(c)
        print(
            label,
            data["passed"],
            data["attempts"],
            data["gateway_matches"],
            data["gateway_peak"],
            data["elapsed_ms"],
            data["api_usd_est"],
        )
    if len({(c["evidence"], c["attempt"]) for c in calls}) != len(calls):
        raise ValueError("duplicate attempts")
    if args.portable:
        for record in stats:
            record.pop("run")
        for record in [*jobs, *calls]:
            record.pop("request_id")
            record.pop("evidence")
    else:
        PublicRefs().redact(stats, jobs, calls)
    args.out.mkdir(exist_ok=True, parents=True)
    (args.out / "runs.json").write_text(json.dumps(stats, indent=2) + "\n")
    for name, rows in [("jobs", jobs), ("attempts", calls)]:
        with (args.out / (name + ".csv")).open("w", newline="") as f:
            if rows:
                w = csv.DictWriter(f, fieldnames=list(rows[0]), lineterminator="\n")
                w.writeheader()
                w.writerows(rows)


if __name__ == "__main__":
    main()
