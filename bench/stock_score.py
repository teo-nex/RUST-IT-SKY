"""Sanitize saved direct control results and replay the delivered ports. No sky_delegate."""

import argparse
import tempfile
from collections import Counter
from pathlib import Path
from statistics import median

from latency_score import total, workload
from paired import digest, read, save, tree_hash
from paired_check import toolchain
from paired_score import dollars, fee, pct, write_csv
from stock import ARMS, IDS, LOCK, MODEL, ORDER, RESEARCH, collect, specs
from stock_exam import APP, exam, grade, quality


def concurrency(calls):
    changes = []
    for c in calls:
        assert c["start_ms"] <= c["end_ms"]
        if c["start_ms"] != c["end_ms"]:
            changes.extend([(c["start_ms"], 1), (c["end_ms"], -1)])
    start = live = peak = overlap = full = 0
    for instant, inc in sorted(changes):
        if live >= 2:
            overlap += instant - start
        if live == 4:
            full += instant - start
        start = instant
        live += inc
        peak = max(live, peak)
    assert live == 0
    return {"peak": peak, "parallel_ms": overlap, "all_four_ms": full}


def rowsummary(row):
    s = total([row])
    w = workload([row])
    flat = {
        k: s[k]
        for k in (
            "model_calls",
            "unpriced_calls",
            "input",
            "cached",
            "missing_cache",
            "cache_fraction_min",
            "output",
            "usd",
            "priced_subtotal_usd",
            "best_missing_cache_usd",
            "zero_cache_usd",
        )
    }
    tests = row["quality"] or {}
    return {
        "run": row["name"],
        "arm": row["arm"],
        "stage": row["stage"],
        "ok": row["ok"],
        "dispatch_ms": row["dispatch_ms"],
        "wall_ms": row["wall_ms"],
        "interruption_ms": row["interruption_ms"],
        "work_ms": row["wall_ms"] - row["interruption_ms"],
        "new_delegations": row["new_delegations"],
        **concurrency(row["calls"]),
        **w,
        **flat,
        "fmt": tests.get("fmt"),
        "clippy": tests.get("clippy"),
        "diagnostics": " ".join(row["independent"].get("diagnostics", [])),
        "raw_pass": row["raw_stage"] == "passed",
        "raw_fmt": row["raw_quality"].get("fmt"),
        "raw_clippy": row["raw_quality"].get("clippy"),
        "edited_modules": " ".join(row["changed"]),
    }


def aggregate(rows):
    result = total(rows)
    stats = [rowsummary(row) for row in rows]
    for key in (
        "work_ms",
        "parallel_ms",
        "all_four_ms",
        "dispatch_ms",
        "interruption_ms",
    ):
        result[key] = sum(s[key] for s in stats)
    for key in ("dispatch_ms", "work_ms", "wall_ms", "usd"):
        result["median_" + key] = (
            median(s[key] for s in stats)
            if all(s[key] is not None for s in stats)
            else None
        )
    result["per_accepted_dispatch_ms"] = (
        round(result["dispatch_ms"] / result["accepted"], 2)
        if result["accepted"]
        else None
    )
    result["peak"] = max(s["peak"] for s in stats)
    result["per_accepted_work_ms"] = (
        round(result["work_ms"] / result["accepted"], 2) if result["accepted"] else None
    )
    result["per_accepted_zero_cache_usd"] = (
        round(result["zero_cache_usd"] / result["accepted"], 8)
        if result["accepted"] and result["zero_cache_usd"] is not None
        else None
    )
    for key in ("fmt", "clippy", "raw_pass", "raw_fmt", "raw_clippy"):
        result["raw_accepted" if key == "raw_pass" else key + "_passed"] = sum(
            s[key] is True for s in stats
        )
    result["all_checks"] = sum(
        s["ok"] and bool(s["fmt"]) and bool(s["clippy"]) for s in stats
    )
    result["changed_modules"] = sum(len(row["changed"]) for row in rows)
    result.update(workload(rows))
    result["effort"] = dict(Counter(c["effort"] for r in rows for c in r["calls"]))
    result["unknown_cache_input"] = sum(
        c["input"] or 0 for r in rows for c in r["calls"] if c["cached"] is None
    )
    return result


def summarize(rows):
    out = {
        arm: aggregate([r for r in rows if r["arm"] == arm]) for arm in ARMS.values()
    }
    out["all"] = aggregate(rows)
    comparisons = {}
    for a, b in (("plain", "swarm"), ("single", "swarm"), ("single", "plain")):
        ref = out[a]
        new = out[b]
        keys = (
            "per_accepted_ms",
            "per_accepted_work_ms",
            "median_dispatch_ms",
            "per_accepted_dispatch_ms",
            "median_wall_ms",
            "median_work_ms",
            "per_accepted_usd",
            "per_accepted_zero_cache_usd",
        )
        item = {k + "_saving_pct": pct(ref[k], new[k]) for k in keys}
        item["min_saving_over_missing_cache_pct"] = None
        if (
            ref["best_missing_cache_usd"]
            and new["per_accepted_usd"] is not None
            and ref["accepted"]
        ):
            item["min_saving_over_missing_cache_pct"] = pct(
                ref["best_missing_cache_usd"] / ref["accepted"], new["per_accepted_usd"]
            )
        item["max_saving_over_missing_cache_pct"] = None
        if (
            ref["per_accepted_usd"]
            and new["best_missing_cache_usd"] is not None
            and new["accepted"]
        ):
            item["max_saving_over_missing_cache_pct"] = pct(
                ref["per_accepted_usd"], new["best_missing_cache_usd"] / new["accepted"]
            )
        pairs = []
        for i in range(1, 4):
            group = {
                row["arm"]: rowsummary(row) for row in rows if row["name"][1] == str(i)
            }
            if group[a]["ok"] and group[b]["ok"]:
                pairs.append([group[a], group[b]])
        item["both_accepted"] = len(pairs)
        for key in ("usd", "work_ms", "wall_ms"):
            item["wins_" + key] = sum(
                y[key] < x[key]
                for x, y in pairs
                if x[key] is not None and y[key] is not None
            )
        comparisons[b + "_over_" + a] = item
    out["comparisons"] = comparisons
    return out


def validate(row, files, raw, tmp, tc):
    name = row["name"]
    assert row["arm"] == ARMS[name[0]]
    assert 0 < row["dispatch_ms"] <= row["wall_ms"] - row["interruption_ms"] + 1
    assert row["new_delegations"] == len(row["proofs"]) <= (1 if name[0] == "a" else 4)
    assert {c["job"] for c in row["calls"]} == {d["job"] for d in row["proofs"]}
    assert concurrency(row["calls"])["peak"] <= row["new_delegations"]
    for c in row["calls"]:
        assert c["model"] == MODEL and c["role"] == "terra"
        assert abs(c["ms"] - c["end_ms"] + c["start_ms"]) <= 20
        if c["input"] is None:
            assert c["status"] == "error"
        else:
            assert fee(c) >= 0
    accepted = {k: v for d in row["proofs"] for k, v in d.get("raw", {}).items()}
    assert accepted == {k: digest(src.encode()) for k, src in raw.items()}
    assert name[0] == "c" or files == raw or (len(raw) < 4 and not files)

    def evaluate(mods, suffix):
        if set(mods) != set(IDS):
            return "incomplete", {}
        dest = tmp / (name + suffix)
        dest.mkdir()
        stage = grade(tmp / "exam", mods, tc, dest)
        return stage, quality(mods, tc, explain=True)

    stage, checks = evaluate(files, "")
    assert row["stage"] == stage and row["ok"] == (stage == "passed")
    assert (row["quality"] or {}) == {
        k: v for k, v in checks.items() if k != "diagnostics"
    }
    orig, orig_checks = evaluate(raw, "raw") if files != raw else (stage, checks)
    return {
        "independent": checks,
        "raw_stage": orig,
        "raw_quality": orig_checks,
        "changed": sorted(k for k in files if files[k] != raw[k]),
        "sha256": {k: digest(v.encode()) for k, v in files.items()},
    }


def archive(port):
    parts = {}
    for job in read(APP / "contracts/recipe.json")["jobs"]:
        for i, symbol in enumerate(job["sources"]):
            file = f"inputs/{job['id']}_{i}.txt"
            src = (APP / "original" / symbol.split("#")[0]).read_bytes()
            text = (port / file).read_bytes()
            assert src.count(text) == 1
            parts[file] = [src.index(text), len(text)]
    return {"spec": read(port / "swarm.json"), "slices": parts}


def rebuild(data, port):
    import shutil

    (port / "inputs").mkdir(parents=True)
    save(port / "swarm.json", data["spec"])
    for name in ("tests", "holdout"):
        shutil.copytree(APP / "contracts" / name, port / name)
    for job in read(APP / "contracts/recipe.json")["jobs"]:
        for i, symbol in enumerate(job["sources"]):
            file = f"inputs/{job['id']}_{i}.txt"
            src = (APP / "original" / symbol.split("#")[0]).read_bytes()
            pos, n = data["slices"][file]
            (port / file).write_bytes(src[pos : pos + n])
    assert tree_hash(port) == read(LOCK)["fixture"]


def inventory(row, port):
    for proof in row["proofs"]:
        group = proof["job"].split("+")
        assert (
            group == list(IDS)
            if row["arm"] == "single"
            else len(group) == 1 and group[0] in IDS
        )
        req, files = specs(port, group)
        assert {k: digest(v) for k, v in files.items()} == proof["inputs"]
        if row["arm"] != "swarm":
            assert (
                proof["task"]
                == req["task"]
                == read(LOCK)["stock_tasks"][proof["job"]]["task"]
            )
        else:
            assert all(
                j["api"] in proof["task"]
                for j in read(port / "swarm.json")["jobs"]
                if j["id"] in group
            )


def bundle(base, name):
    dest = base / name
    row = read(dest / "result.json")
    evidence, mods, raw = collect(dest, base / "port", name)
    assert all(row[k] == v for k, v in evidence.items())
    for key, values in [("modules", mods), ("raw", raw)]:
        if values:
            assert values == read(dest / (key + ".json"))
    return row, {
        "delivered": mods,
        "raw": {k: v for k, v in raw.items() if mods.get(k) != v},
    }


def ledger_index(rows, ledger):
    index = {(g["name"], g["job"], g["attempt"]): g for g in ledger["trial"]}
    assert len(index) == len(ledger["trial"]) == sum(len(r["calls"]) for r in rows)
    for row in rows:
        for c in row["calls"]:
            g = index[row["name"], c["job"], c["attempt"]]
            assert c["start_ms"] == g["start_ms"] and c["end_ms"] == g["end_ms"]
            if g["status"] is not None:
                assert not g["cache_write"] and abs(g["delta_ms"]) <= 1000
                if c["input"] is not None:
                    assert g["status"] == 200 and c["cached"] == g["cache_read"]
                else:
                    assert g["status"] == 429
    return index


def export(rows, ledger, dest):
    table = ledger_index(rows, ledger)
    save(dest / "summary.json", summarize(rows))
    write_csv(dest / "runs.csv", [rowsummary(r) for r in rows])
    calls = []
    for row in rows:
        for c in row["calls"]:
            g = table[row["name"], c["job"], c["attempt"]]
            cost = dollars(fee(c)) if c["input"] is not None else None
            calls.append(
                {
                    "run": row["name"],
                    **c,
                    "usd": cost,
                    "gateway_http": g["status"],
                    "gateway_ms": g["provider_ms"],
                }
            )
    write_csv(dest / "calls.csv", calls)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--collect",
        type=Path,
        help="Import the original local run folders and sanitized ledger",
    )
    parser.add_argument(
        "--out",
        type=Path,
        help="Destination for a new study or folder of receipts to verify",
    )
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Enable Python assertions")
    lock = read(LOCK)
    assert tree_hash(APP / "original") == lock["original"]
    assert lock["order"] == ORDER and lock["arms"] == ARMS
    base = args.collect.resolve() if args.collect else None
    out = args.out.resolve() if args.out else RESEARCH
    out.mkdir(exist_ok=True, parents=True)
    with tempfile.TemporaryDirectory() as d:
        tmp = Path(d).resolve()
        tc = toolchain()
        assert exam(tmp / "exam") == lock["exam"]
        data = archive(base / "port") if base else read(out / "slices.json")
        rebuild(data, tmp / "port")
        ledger_file = (base or out) / "ledger.json"
        ledger = read(ledger_file) if ledger_file.exists() else None
        rows = []
        candidates = {}
        stored = [] if base else read(out / "receipts.json")
        for i, name in enumerate(ORDER):
            if base:
                row, files = bundle(base, name)
            else:
                row, files = stored[i], read(out / "candidates" / (name + ".json"))
            assert row["name"] == name
            inventory(row, tmp / "port")
            delivered = files["delivered"]
            raw = delivered | files["raw"]
            extra = validate(row, delivered, raw, tmp, tc)
            if not base:
                assert all(row[k] == v for k, v in extra.items())
            row.update(extra)
            rows.append(row)
            candidates[name] = files
        # Swarm uses a deterministic key scoped to the project. Require fresh events
        # and final receipts globally, plus unique request IDs within each project.
        proofs = [p for row in rows for p in row["proofs"]]
        ids = {
            (row["name"], p["request_sha256"]) for row in rows for p in row["proofs"]
        }
        assert len(ids) == len(proofs) <= 27
        for key in ("final_sha256", "log_sha256"):
            assert len({p[key] for p in proofs}) == len(proofs)
        if base and ledger is None:
            ledger = {
                "method": "No independent gateway export provided",
                "trial": [
                    {
                        **{k: c[k] for k in ("job", "attempt", "start_ms", "end_ms")},
                        "name": r["name"],
                        "result": "unmatched",
                        "status": None,
                        "provider_ms": None,
                    }
                    for r in rows
                    for c in r["calls"]
                ],
            }
        assert ledger
        export(rows, ledger, tmp)
        if base:
            save(out / "slices.json", data)
            save(out / "ledger.json", ledger)
            save(out / "receipts.json", rows)
            (out / "candidates").mkdir(exist_ok=True)
            for name, files in candidates.items():
                save(out / "candidates" / (name + ".json"), files)
        else:
            assert stored == rows
        for filename in ("runs.csv", "calls.csv", "summary.json"):
            content = (tmp / filename).read_bytes()
            if base:
                (out / filename).write_bytes(content)
            else:
                assert (out / filename).read_bytes() == content
        result = read(tmp / "summary.json")["all"]
        print(
            f"{len(rows)} runs, {len(ids)} delegations, {result['model_calls']} model requests, {result['accepted']} accepted, USD {result['priced_subtotal_usd']} priced"
        )


if __name__ == "__main__":
    main()
