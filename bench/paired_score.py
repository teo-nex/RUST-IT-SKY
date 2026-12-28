"""Reconcile paired runs, or recompute prices and statistics offline."""

import argparse
import csv
import itertools
import math
import statistics
from pathlib import Path

from paired import digest, read, save, tree_hash
from report import trace

# USD per 100M tokens. Use integer 1e-8 USD units through aggregation.
RATES = {"astra": (800, 40, 4000), "terra": (100, 5, 500)}


def fee(r, cache="reported"):
    u, c, o = r["input"], r["cached"], r["output"]
    if (
        u is None
        or o is None
        or u > 272000
        or min(u, o, c or 0) < 0
        or (c or 0) > u
        or r.get("cache_write")
    ):
        raise ValueError("unmetered or unsupported tariff")
    if cache == "zero":
        c = 0
    elif cache == "best" and c is None:
        c = u
    else:
        c = c or 0
    a, b, d = RATES[r["role"]]
    return (u - c) * a + c * b + o * d


def dollars(units):
    return round(units / 100_000_000, 8)


def total(rows):
    calls = [c for row in rows for c in row["calls"]]
    accepted = sum(row["ok"] for row in rows)
    ms = sum(r["wall_ms"] for r in rows)
    cost = sum(fee(c) for c in calls)
    full = sum(fee(c, "zero") for c in calls)
    i = sum(c["input"] for c in calls)
    k = sum(c["cached"] or 0 for c in calls)
    return {
        "attempts": len(rows),
        "accepted": accepted,
        "model_calls": len(calls),
        "astra_calls": sum(c["role"] == "astra" for c in calls),
        "terra_calls": sum(c["role"] == "terra" for c in calls),
        "input": i,
        "cached": k,
        "missing_cache": sum(c["cached"] is None for c in calls),
        "cache_fraction_min": round(k / i, 6) if i else None,
        "output": sum(c["output"] for c in calls),
        "astra_usd": dollars(sum(fee(c) for c in calls if c["role"] == "astra")),
        "terra_usd": dollars(sum(fee(c) for c in calls if c["role"] == "terra")),
        "usd": dollars(cost),
        "zero_cache_usd": dollars(full),
        "best_missing_cache_usd": dollars(sum(fee(c, "best") for c in calls)),
        "wall_ms": ms,
        "per_accepted_usd": dollars(cost / accepted) if accepted else None,
        "per_accepted_ms": round(ms / accepted, 2) if accepted else None,
        "local": sum(r.get("local", 0) for r in rows),
        "new_delegations": sum(r.get("new_delegations", 0) for r in rows),
    }


def pct(old, new):
    if not old or new is None:
        return None
    return round(100 * (1 - new / old), 3)


def compare(pairs):
    a = total([p["solo"] for p in pairs])
    b = total([p["swarm"] for p in pairs])
    result = {"solo": a, "swarm": b}
    for key in [
        "per_accepted_usd",
        "per_accepted_ms",
        "usd",
        "wall_ms",
        "zero_cache_usd",
    ]:
        result[key + "_saving_pct"] = pct(a[key], b[key])
    return result


def exclusive_wait(calls, threshold_ms):
    """Time covered only by slow calls, retaining overlap with shorter calls."""
    cuts = sorted({c[k] for c in calls for k in ("start_ms", "end_ms")})
    wait = 0
    for start, end in itertools.pairwise(cuts):
        live = [c for c in calls if c["start_ms"] <= start < c["end_ms"]]
        if live and all(c["ms"] >= threshold_ms for c in live):
            wait += end - start
    return wait


def latency_sensitivity(pairs, threshold_ms=240000):
    """Post-hoc sensitivity. Never alter raw receipts or impute API discounts."""
    arms = ("solo", "swarm")
    retained = [
        p
        for p in pairs
        if all(c["ms"] < threshold_ms for arm in arms for c in p[arm]["calls"])
    ]
    estimate = {}
    for arm in arms:
        removed = sum(exclusive_wait(p[arm]["calls"], threshold_ms) for p in pairs)
        estimate[arm] = {
            "slow_calls": sum(
                c["ms"] >= threshold_ms for p in pairs for c in p[arm]["calls"]
            ),
            "removed_ms": removed,
            "estimated_wall_ms": sum(p[arm]["wall_ms"] for p in pairs) - removed,
        }
    return {
        "threshold_ms": threshold_ms,
        "retained_tasks": [p["spec"]["name"] for p in retained],
        "measured_retained_pairs": compare(retained),
        "adjusted_full_panel": estimate,
    }


def summarize(pairs):
    both = [p for p in pairs if p["solo"]["ok"] and p["swarm"]["ok"]]
    groups = {
        "all": pairs,
        "both_accepted": both,
        "native": pairs[:2],
        "mixed": pairs[2:4],
        "python": pairs[4:6],
        "chains": pairs[6:],
        "all_python": pairs[4:],
    }
    answer = {key: compare(members) for key, members in groups.items()}
    for key in ("usd", "wall_ms"):
        differences = [total([p["solo"]])[key] - total([p["swarm"]])[key] for p in both]
        answer["both_accepted"][key + "_wins"] = sum(x > 0 for x in differences)
    answer["both_accepted"]["joint_wins"] = sum(
        total([p["solo"]])["usd"] > total([p["swarm"]])["usd"]
        and p["solo"]["wall_ms"] > p["swarm"]["wall_ms"]
        for p in both
    )
    # Exploratory diagnostics, not extra samples or inferential intervals.
    for arm in ("solo", "swarm"):
        rows = [p[arm] for p in both]
        if rows:
            answer["both_accepted"][arm]["median_ms"] = statistics.median(
                r["wall_ms"] for r in rows
            )
            answer["both_accepted"][arm]["median_usd"] = statistics.median(
                total([r])["usd"] for r in rows
            )
    omitted = {}
    for j, p in enumerate(pairs):
        values = compare(pairs[:j] + pairs[j + 1 :])
        omitted[p["spec"]["name"]] = {
            k: values[k]
            for k in ("per_accepted_usd_saving_pct", "per_accepted_ms_saving_pct")
        }
    answer["leave_one_out"] = omitted
    answer["latency_sensitivity"] = latency_sensitivity(pairs)
    return answer


def collect(base, manifest, *, allow_missing=False):
    pairs = []
    for spec in manifest:
        root = base / spec["name"]
        assert tree_hash(root / "port") == spec["fixture"]
        pair = {"spec": spec}
        for arm in spec["order"]:
            where = root / arm
            r = read(where / "result.json")
            assert (
                r["fixture"] == spec["fixture"]
                and r["arm"] == arm
                and r["name"] == spec["name"]
            )
            p = r["parent"]
            assert (
                p["model"] == "gpt-6.3-astra"
                and p["effort_actual"] == "medium"
                and p["total"] == p["input"] + p["output"]
            )
            assert p["tool"] == ("submit_port" if arm == "solo" else "swarm_run")
            sanitized = {k: r[k] for k in ("ok", "stage", "wall_ms")}
            sanitized["exam_ms"] = r.get("exam_ms")
            if not r["ok"]:
                assert r["error"] in (
                    "compile",
                    "oracle",
                    "incomplete swarm",
                    "module inventory",
                    "bad source size",
                )
                sanitized["error"] = r["error"]
            sanitized["source_sha256"] = (
                digest((where / "modules.json").read_bytes())
                if (where / "modules.json").exists()
                else None
            )
            if r["ok"]:
                assert (
                    r["tests"] >= 2 * spec["modules"]
                    and (where / "oracle.log").is_file()
                )
                sanitized["exam_tests"] = r["tests"]
            calls = sanitized["calls"] = [{"role": "astra", **p}]
            if arm == "swarm":
                raw = read(where / "tool.json")
                rep = read(Path(raw["report"]))
                s = rep["summary"]
                if s["integrated"]:
                    candidate = read(where / "modules.json")
                    for mod, source in candidate.items():
                        assert (
                            digest(source.encode())
                            == rep["candidate_sha256"][mod + ".rs"]
                        )
                assert s["total"] == s["local_modules_with_holdout"] == spec["modules"]
                assert (
                    s["new_delegations"] <= spec["budget"]
                    and not s["cache_hits"]
                    and not s["recovered"]
                )
                gaps = s["meter"]["coverage_gaps"] or s["usage_incomplete"]
                if gaps:
                    assert allow_missing and s["meter"]["api_usd_est"] is None
                assert (
                    s["model"] == "codex/gpt-6.1-terra"
                    and s["sky"] == "0.1.0-beta.5.0.10"
                )
                sanitized.update(
                    engine_ms=s["elapsed_ms"],
                    local=s["local_translations"],
                    new_delegations=s["new_delegations"],
                    integrated=s["integrated"],
                    modules_passed=s["passed"],
                    peak_sky=s["meter"]["peak_in_flight_sky_requests"],
                )
                for name, b in rep["batches"].items():
                    if b.get("mode") != "new":
                        continue
                    logs = trace(spec["name"], name, b)
                    for x, stored in zip(logs, b["attempts"], strict=True):
                        assert (
                            x["start_ms"] == stored["start_ms"]
                            and x["end_ms"] == stored["end_ms"]
                        )
                        c = {
                            k: x[k]
                            for k in (
                                "job",
                                "attempt",
                                "start_ms",
                                "end_ms",
                                "ms",
                                "input",
                                "cached",
                                "output",
                                "reasoning",
                            )
                        }
                        c.update(
                            role="terra",
                            model=b["model"],
                            effort_requested=stored.get("effort"),
                            cache_write=stored["usage"].get("cache_write_tokens"),
                        )
                        if x["api_usd_est"] is None:
                            assert gaps and stored["status"] == "error"
                            assert c["input"] is None and c["output"] is None
                            c["status"] = "error"
                        else:
                            assert math.isclose(
                                dollars(fee(c)), x["api_usd_est"], abs_tol=1e-10
                            )
                        calls.append(c)
                assert len(calls) - 1 == s["meter"]["attempts"]
                assert math.isclose(
                    dollars(sum(fee(c) for c in calls[1:] if c["input"] is not None)),
                    s["meter"]["priced_subtotal_usd" if gaps else "api_usd_est"],
                    abs_tol=1e-10,
                )
                for k, rawkey in (
                    ("input", "input_tokens"),
                    ("cached", "cached_input_tokens"),
                    ("output", "output_tokens"),
                ):
                    assert (
                        sum(x[k] or 0 for x in calls[1:])
                        == s["reported_new_tokens"][rawkey]
                    )
            pair[arm] = sanitized
        pairs.append(pair)
    return pairs


def validate(pairs, panel):
    if [p["spec"] for p in pairs] != panel:
        raise ValueError("manifest mismatch")
    previous = 0
    for p in pairs:
        spec = p["spec"]
        for arm in spec["order"]:
            r = p[arm]
            parent, *workers = r["calls"]
            assert parent["role"] == "astra" and parent["model"] == "gpt-6.3-astra"
            assert parent["effort_requested"] == parent["effort_actual"] == "medium"
            assert parent["http"] == 200 and parent["state"] == "completed"
            assert parent["input"] + parent["output"] == parent["total"]
            assert parent["tool"] == ("submit_port" if arm == "solo" else "swarm_run")
            assert previous <= parent["start_ms"] <= parent["end_ms"]
            assert 0 <= parent["ms"] <= r["wall_ms"]
            previous = parent["end_ms"]
            for w in workers:
                assert arm == "swarm" and w["role"] == "terra"
                assert w["model"] in ("gpt-6.1-terra", "codex/gpt-6.1-terra")
                assert parent["end_ms"] <= w["start_ms"] <= w["end_ms"]
                previous = max(previous, w["end_ms"])
            if arm == "swarm":
                assert (
                    len({c["job"] for c in workers})
                    == r["new_delegations"]
                    <= spec["budget"]
                )
                assert 0 <= r["local"] <= spec["native_count"]
                assert (
                    not r["ok"]
                    or r["integrated"]
                    and r["modules_passed"] == spec["modules"]
                )
            assert r["ok"] == (r["stage"] == "passed")
            if r["ok"]:
                assert r["exam_tests"] == spec["modules"] * 2
                assert len(r["source_sha256"]) == 64
            for c in r["calls"]:
                fee(c)


def write_csv(path, items):
    with path.open("w") as f:
        writer = csv.DictWriter(f, fieldnames=list(items[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(items)


def output(pairs, dest):
    dest.mkdir(exist_ok=True, parents=True)
    save(dest / "summary.json", summarize(pairs))
    rows = []
    calls = []
    for pair in pairs:
        spec = pair["spec"]
        for arm in spec["order"]:
            entry = pair[arm]
            rows.append(
                {
                    "task": spec["name"],
                    "arm": arm,
                    "stage": entry["stage"],
                    **total([entry]),
                }
            )
            for x in entry["calls"]:
                calls.append(
                    {
                        "task": spec["name"],
                        "arm": arm,
                        **{
                            k: x.get(k)
                            for k in (
                                "role",
                                "model",
                                "job",
                                "attempt",
                                "start_ms",
                                "end_ms",
                                "ms",
                                "input",
                                "cached",
                                "output",
                                "reasoning",
                                "effort_requested",
                                "effort_actual",
                            )
                        },
                        "usd": dollars(fee(x)),
                    }
                )
    write_csv(dest / "runs.csv", rows)
    write_csv(dest / "calls.csv", calls)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--collect", type=Path)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    root = Path(__file__).resolve().parents[1] / "research/paired"
    panel = read(root / "panel.json")
    if args.collect:
        pairs = collect(args.collect, panel)
        args.output.mkdir(exist_ok=True, parents=True)
        save(args.output / "receipts.json", pairs)
    else:
        pairs = read(root / "receipts.json")
    validate(pairs, panel)
    output(pairs, args.output)


if __name__ == "__main__":
    main()
