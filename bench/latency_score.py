"""Publish synthetic trial receipts and regrade offline, without model requests."""

import argparse
import statistics
import tempfile
from pathlib import Path

from latency import DATA, NAMES, PANEL, location, schedule
from paired import digest, prepare, read, save, tree_hash, verify
from paired_check import toolchain
from paired_replay import exam_id
from paired_score import collect, dollars, fee, pct, write_csv
from paired_score import total as metered_total

BASE = DATA / "latency"


def workload(rows):
    """Sum worker intervals once per in-flight request, then once per wall clock."""
    span = busy = 0
    for row in rows:
        workers = sorted(
            (c["start_ms"], c["end_ms"]) for c in row["calls"] if c["role"] == "terra"
        )
        end = 0
        for a, b in workers:
            assert 0 <= a <= b
            span += b - a
            busy += max(0, b - max(a, end))
            end = max(b, end)
    return {
        "terra_interval_ms": span,
        "terra_busy_ms": busy,
        "terra_overlap_ms": span - busy,
    }


def total(rows):
    # No guesses about unmetered attempts. Time and failures remain in all totals.
    known = [
        dict(r, calls=[c for c in r["calls"] if c["input"] is not None]) for r in rows
    ]
    out = metered_total(known)
    missing = [c for r in rows for c in r["calls"] if c["input"] is None]
    out["unpriced_calls"] = len(missing)
    out["priced_subtotal_usd"] = out["usd"]
    if missing:
        out["model_calls"] += len(missing)
        for role in ("terra", "astra"):
            n = sum(c["role"] == role for c in missing)
            if n:
                out[role + "_calls"] += n
                out[role + "_usd"] = None
        for key in (
            "usd",
            "per_accepted_usd",
            "zero_cache_usd",
            "best_missing_cache_usd",
            "cache_fraction_min",
        ):
            out[key] = None
    return out


def trial(base, spec, variant):
    dest = location(base, spec, variant)
    arm = dest.name
    assert tree_hash(dest.parent / "port") == spec["fixture"]
    row = read(dest / "result.json")
    raw = read(dest / "tool.json") if (dest / "tool.json").exists() else None
    if row["stage"] == "parent":
        raise ValueError(f"{variant} {spec['name']}: inspect incomplete usage first")
    result = collect(base / variant, [dict(spec, order=[arm])], allow_missing=True)[0][
        arm
    ]
    if raw:
        s = raw["summary"]
        assert s["deps"] == ("parallel" if variant == "fast" else "full")
        assert s["meter"]["peak_in_flight_sky_requests"] <= 3
        assert s["pack"] == 1 and s["native"] == "auto"
        if variant == "fast":
            assert s["python"] == "auto"
        result.update(
            local_python=s.get("local_python", 0),
            parallel_drafts=s.get("parallel_drafts", 0),
            lint_count=len(s.get("clippy") or []),
            group_check=s.get("local_group_check", False),
        )
    return dict(task=spec["name"], variant=variant, **result)


def export(base):
    records = [trial(base, spec, variant) for spec, variant in schedule()]
    dest = BASE / "candidates"
    dest.mkdir(exist_ok=True)
    for (spec, variant), r in zip(schedule(), records, strict=True):
        src = location(base, spec, variant)
        if r["source_sha256"]:
            buf = (src / "modules.json").read_bytes()
            assert digest(buf) == r["source_sha256"]
            (dest / f"{r['task']}-{variant}.json").write_bytes(buf)
        assert (
            exam_id(src.parent / "port")
            == read(DATA / "paired/candidates/exams.json")[r["task"]]
        )
    save(BASE / "receipts.json", records)
    save(BASE / "bins.json", read(base / "bins.json"))
    return records


def validate(records):
    end = 0
    for (s, k), r in zip(schedule(), records, strict=True):
        assert (r["task"], r["variant"]) == (s["name"], k)
        parent, *workers = r["calls"]
        assert (
            parent["model"] == "gpt-6.3-astra"
            and parent["effort_actual"] == "medium"
            and parent["role"] == "astra"
        )
        assert parent["tool"] == ("submit_port" if k == "solo" else "swarm_run")
        assert parent["http"] == 200 and parent["state"] == "completed"
        assert parent["start_ms"] >= end
        end = parent["end_ms"]
        assert parent["ms"] <= r["wall_ms"]
        assert r["ok"] == (r["stage"] == "passed")
        assert not r["ok"] or r["exam_tests"] == s["modules"] * 2
        if k != "solo":
            assert (
                len({c["job"] for c in workers}) == r["new_delegations"] <= s["budget"]
            )
            assert r["local"] <= s["modules"] and r["local_python"] <= r["local"]
            assert not r["ok"] or (
                r["integrated"] and r["modules_passed"] == s["modules"]
            )
        for c in workers:
            assert (
                k != "solo"
                and c["model"] == "codex/gpt-6.1-terra"
                and c["role"] == "terra"
            )
            assert parent["end_ms"] <= c["start_ms"] <= c["end_ms"]
            end = max(c["end_ms"], end)
        for c in r["calls"]:
            if c["input"] is None:
                assert c["status"] == "error" and c["output"] is None
            else:
                fee(c)
    for s in PANEL:
        assert (
            len(
                {
                    r["calls"][0]["request_sha256"]
                    for r in records
                    if r["task"] == s["name"] and r["variant"] != "solo"
                }
            )
            == 1
        )


def regrade(records):
    tc = toolchain()
    exams = read(DATA / "paired/candidates/exams.json")
    grades = []
    with tempfile.TemporaryDirectory() as work:
        root = Path(work) / "cases"
        prepare(root, None)
        for (spec, variant), r in zip(schedule(), records, strict=True):
            task = spec["name"]
            project = root / task / "port"
            assert exam_id(project) == exams[task]
            src = BASE / "candidates" / f"{task}-{variant}.json"
            if r["source_sha256"] is None:
                assert not r["ok"] and not src.exists()
                grade = "not_delivered"
            else:
                assert digest(src.read_bytes()) == r["source_sha256"]
                path = root / task / variant
                path.mkdir()
                try:
                    count = verify(project, read(src), tc, path)
                    assert count == spec["modules"] * 2
                    grade = "passed"
                except (RuntimeError, ValueError) as e:
                    grade = str(e)
                assert grade == r.get("error", "passed")
            grades.append(
                {"task": task, "variant": variant, "grade": grade, "match": True}
            )
    return grades


def group(items):
    result = {}
    for variant in NAMES.values():
        sub = [r for r in items if r["variant"] == variant]
        if not sub:
            continue
        a = result[variant] = total(sub)
        a.update(workload(sub))
        a["median_ms"] = statistics.median(r["wall_ms"] for r in sub)
        a["parent_ms"] = sum(r["calls"][0]["ms"] for r in sub)
        a["engine_ms"] = sum(r.get("engine_ms", 0) for r in sub)
        a["local_python"] = sum(r.get("local_python", 0) for r in sub)
        a["requests_over_240s"] = sum(
            c["ms"] >= 240000 for r in sub for c in r["calls"]
        )
    if "fast" in result:
        for old in ("previous", "solo"):
            if old not in result:
                continue
            comparisons = {}
            for key in [
                "per_accepted_ms",
                "per_accepted_usd",
                "wall_ms",
                "usd",
                "median_ms",
            ]:
                comparisons[key + "_saving_pct"] = pct(
                    result[old][key], result["fast"][key]
                )
            by_task = {r["task"]: r for r in items if r["variant"] == old and r["ok"]}
            matched = [
                r
                for r in items
                if r["variant"] == "fast" and r["ok"] and r["task"] in by_task
            ]
            comparisons["both_passed"] = len(matched)
            comparisons["fast_wins_time"] = sum(
                r["wall_ms"] < by_task[r["task"]]["wall_ms"] for r in matched
            )
            priced_pairs = [
                (total([r])["usd"], total([by_task[r["task"]]])["usd"]) for r in matched
            ]
            comparable = [(a, b) for a, b in priced_pairs if None not in (a, b)]
            comparisons["both_priced_passes"] = len(comparable)
            comparisons["fast_wins_usd"] = sum(a < b for a, b in comparable)
            result[f"fast_vs_{old}"] = comparisons
    return result


def output(records, dest):
    dest.mkdir(parents=True, exist_ok=True)
    accepted = {
        s["name"]
        for s in PANEL
        if all(r["ok"] for r in records if r["task"] == s["name"])
    }

    def select(specs):
        names = {s["name"] for s in specs}
        return group([r for r in records if r["task"] in names])

    def paired(other):
        eligible = {
            r["task"]
            for r in records
            if r["variant"] == other and r["ok"] and not total([r])["unpriced_calls"]
        }
        eligible &= {
            r["task"]
            for r in records
            if r["variant"] == "fast" and r["ok"] and not total([r])["unpriced_calls"]
        }
        return {
            "tasks": sorted(eligible),
            "results": group(
                [
                    r
                    for r in records
                    if r["task"] in eligible and r["variant"] in (other, "fast")
                ]
            ),
        }

    slow_tasks = {
        r["task"] for r in records if any(c["ms"] >= 240000 for c in r["calls"])
    }
    end = records[-1]["calls"][0]["start_ms"] + records[-1]["wall_ms"]
    elapsed = end - records[0]["calls"][0]["start_ms"]
    assert elapsed >= sum(r["wall_ms"] for r in records) - 5
    save(
        dest / "summary.json",
        {
            "experiment_ms": elapsed,
            "measured_ms": sum(r["wall_ms"] for r in records),
            "all": group(records),
            "successful_priced_vs_previous": paired("previous"),
            "successful_priced_vs_solo": paired("solo"),
            "over_240s_tasks": sorted(slow_tasks),
            "common_under_240s": group(
                [r for r in records if r["task"] in accepted - slow_tasks]
            )
            if slow_tasks
            else None,
            "common": group([r for r in records if r["task"] in accepted]),
            "native": select(PANEL[:2]),
            "mixed": select(PANEL[2:4]),
            "simple_python": select(PANEL[4:6]),
            "chains": select(PANEL[6:]),
            "python": select(PANEL[4:]),
        },
    )
    rows = []
    calls = []
    for r in records:
        tag = {"task": r["task"], "variant": r["variant"]}
        rows.append(
            {
                **tag,
                "stage": r["stage"],
                "parent_ms": r["calls"][0]["ms"],
                "engine_ms": r.get("engine_ms"),
                "local_python": r.get("local_python", 0),
                "peak_sky": r.get("peak_sky", 0),
                **workload([r]),
                **total([r]),
            }
        )
        for x in r["calls"]:
            calls.append(
                {
                    **tag,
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
                    "usd": dollars(fee(x)) if x["input"] is not None else None,
                }
            )
    write_csv(dest / "runs.csv", rows)
    write_csv(dest / "calls.csv", calls)


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--collect", type=Path)
    ap.add_argument("--output", type=Path, required=True)
    ap.add_argument("--regrade", action="store_true")
    args = ap.parse_args()
    records = export(args.collect) if args.collect else read(BASE / "receipts.json")
    validate(records)
    output(records, args.output)
    if args.regrade:
        save(args.output / "grades.json", regrade(records))
