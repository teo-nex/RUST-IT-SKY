"""One installed executable. No Astra. Fail closed on an interrupted invocation."""

import argparse
import math
import os
import shutil
import tempfile
import time
from pathlib import Path

from client import Client
from latency import DATA, PANEL
from latency_score import total, workload
from paired import digest, prepare, read, save, tree_hash, verify
from paired_check import toolchain
from paired_replay import exam_id
from paired_score import dollars, fee, pct, write_csv
from report import trace

BASE = DATA / "latency"


def schedule():
    for index, spec in enumerate(PANEL):
        order = ["parallel", "full"] if index % 2 == 0 else ["full", "parallel"]
        for mode in order if index >= 6 else ["parallel"]:
            yield spec, mode, 3 if index >= 6 else 0


def invoke(c, folder, spec, mode, budget, tc):
    port = folder / "port"
    assert tree_hash(port) == spec["fixture"]
    plan = c.call("swarm_plan", project=str(port), pack=1)
    assert plan["parallel_ready"] and plan["modules"] == spec["modules"]
    (folder / "sent").touch(exist_ok=False)
    t = time.monotonic()
    tool = c.call(
        "swarm_run",
        project=str(port),
        budget=budget,
        jobs=3,
        pack=1,
        deps=mode,
        python="auto",
        native="auto",
    )
    mcp_ms = round((time.monotonic() - t) * 1000)
    s = tool["summary"]
    stage = "incomplete"
    if s["integrated"]:
        modules = {
            j["id"]: (Path(tool["candidate"]) / (j["id"] + ".rs")).read_text()
            for j in read(port / "swarm.json")["jobs"]
        }
        try:
            assert verify(port, modules, tc, folder) == 2 * spec["modules"]
            stage = "passed"
        except (ValueError, RuntimeError) as err:
            stage = str(err)
            assert stage in ("oracle", "test_build", "compile", "module inventory")
    wall_ms = round((time.monotonic() - t) * 1000)
    if s["integrated"]:
        save(folder / "modules.json", modules)
    save(folder / "tool.json", tool)
    save(
        folder / "result.json",
        {
            "task": spec["name"],
            "mode": mode,
            "ok": stage == "passed",
            "stage": stage,
            "mcp_ms": mcp_ms,
            "wall_ms": wall_ms,
        },
    )


def collect(folder, spec, mode, budget):
    row = read(folder / "result.json")
    assert row["task"] == spec["name"] and row["mode"] == mode
    report = read(Path(read(folder / "tool.json")["report"]))
    s = report["summary"]
    assert (
        s["jobs"] == 3
        and s["pack"] == 1
        and s["deps"] == mode
        and s["python"] == s["native"] == "auto"
    )
    assert (
        s["total"] == s["local_modules_with_holdout"] == spec["modules"]
        and s["new_delegations"] <= budget
    )
    assert not s["cache_hits"] and not s["recovered"]
    assert tree_hash(folder / "port") == spec["fixture"]
    if s["integrated"]:
        for mod, code in read(folder / "modules.json").items():
            assert digest(code.encode()) == report["candidate_sha256"][mod + ".rs"]
    calls = []
    for job, b in report["batches"].items():
        if b.get("mode") != "new":
            continue
        for x, a in zip(trace(row["task"], job, b), b["attempts"], strict=True):
            c = {
                k: x[k]
                for k in (
                    "job",
                    "attempt",
                    "start_ms",
                    "end_ms",
                    "ms",
                    "input",
                    "output",
                    "cached",
                    "reasoning",
                )
            }
            c.update(
                role="terra",
                model=b["model"],
                cache_write=a["usage"].get("cache_write_tokens"),
                status=a["status"],
            )
            assert a["start_ms"] == c["start_ms"] and a["end_ms"] == c["end_ms"]
            if c["input"] is not None:
                assert math.isclose(dollars(fee(c)), x["api_usd_est"], abs_tol=1e-10)
            else:
                assert c["status"] == "error" and c["output"] is None
            calls.append(c)
    meter = s["meter"]
    row.update(
        calls=calls,
        new_delegations=s["new_delegations"],
        engine_ms=s["elapsed_ms"],
        local=s["local_translations"],
        pause=s["provider_pause"],
        peak=meter["peak_in_flight_sky_requests"],
        drafts=s["parallel_drafts"],
        lint_count=len(s.get("clippy") or []),
    )
    assert len(calls) == meter["attempts"]
    assert len({c["job"] for c in calls}) == row["new_delegations"]
    assert math.isclose(
        total([row])["priced_subtotal_usd"], meter["priced_subtotal_usd"], abs_tol=1e-10
    )
    assert not row["ok"] or s["integrated"]
    return row


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("work", type=Path, nargs="?")
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--live", action="store_true")
    mode.add_argument("--verify", action="store_true")
    args = parser.parse_args()
    if args.verify:
        return offline()
    if args.work is None:
        parser.error("--live requires a workspace")
    base = args.work.resolve()
    tc = toolchain()
    binary = Path.home() / ".local/bin/sky-swarm"
    sha = read(BASE / "local.json")["binary_sha256"]
    assert digest(binary.read_bytes()) == sha
    assert sum(x[2] for x in schedule()) == 24
    with Client() as c:
        if not base.exists():
            prepare(base, c)
        assert read(base / "panel.json") == PANEL
        wait_until = 0
        data = []
        for spec, mode, budget in schedule():
            path = base / mode / spec["name"]
            fresh = not (path / "result.json").exists()
            if fresh:
                if budget and wait_until > time.time():
                    time.sleep(max(0, wait_until - time.time()))
                shutil.copytree(base / spec["name"] / "port", path / "port")
                print("starting", spec["name"], mode, flush=True)
                invoke(c, path, spec, mode, budget, tc)
            row = collect(path, spec, mode, budget)
            data.append(row)
            if budget:
                wait_until = (path / "result.json").stat().st_mtime + 60
            save(base / "measured.json", data)
            if fresh:
                print(
                    row["task"],
                    mode,
                    row["stage"],
                    row["wall_ms"],
                    len(row["calls"]),
                    total([row])["usd"],
                    flush=True,
                )
                if row["pause"] or total([row])["unpriced_calls"]:
                    raise SystemExit("inspect before continuation")
        assert digest(binary.read_bytes()) == sha
        export(base, data, sha)


def export(base, data, sha, out=BASE / "control"):
    def stats(rows):
        return {
            **total(rows),
            **workload(rows),
            "mcp_ms": sum(r["mcp_ms"] for r in rows),
        }

    common = {
        s["name"]
        for s in PANEL[6:]
        if all(r["ok"] for r in data if r["task"] == s["name"])
    }

    def pair(rows):
        arms = {
            m: stats([r for r in rows if r["mode"] == m]) for m in ("full", "parallel")
        }
        for field in (
            "wall_ms",
            "mcp_ms",
            "usd",
            "per_accepted_ms",
            "per_accepted_usd",
        ):
            arms[field + "_saving_pct"] = pct(
                arms["full"][field], arms["parallel"][field]
            )
        return arms

    result = {
        "binary_sha256": sha,
        "ten": stats([r for r in data if r["mode"] == "parallel"]),
        "heavy": pair(data[6:]),
        "common": pair([r for r in data if r["task"] in common]),
    }
    out.mkdir(exist_ok=True)
    rows = []
    for (spec, mode, budget), r in zip(schedule(), data, strict=True):
        assert (
            r["task"] == spec["name"]
            and r["mode"] == mode
            and r["new_delegations"] <= budget
        )
        path = base / mode / r["task"] / "modules.json"
        if path.exists():
            r["sha256"] = digest(path.read_bytes())
            shutil.copyfile(path, out / (spec["name"] + "-" + mode + ".json"))
        rows.append(
            {
                **{k: v for k, v in r.items() if k not in ("calls", "sha256")},
                **stats([r]),
            }
        )
    write_csv(out / "runs.csv", rows)
    save(out / "summary.json", result)
    save(out / "receipts.json", data)


def offline():
    root = BASE / "control"
    data = read(root / "receipts.json")
    sha = read(BASE / "local.json")["binary_sha256"]
    expected = read(DATA / "paired/candidates/exams.json")
    tc = toolchain()
    passed = 0
    with tempfile.TemporaryDirectory() as work:
        base = Path(work) / "cases"
        prepare(base, None)
        for (spec, mode, budget), r in zip(schedule(), data, strict=True):
            name = spec["name"]
            src = root / (name + "-" + mode + ".json")
            assert (
                r["task"] == name
                and r["mode"] == mode
                and r["ok"] == (r["stage"] == "passed")
            )
            assert r["new_delegations"] == len({c["job"] for c in r["calls"]}) <= budget
            assert r["peak"] <= 3 and r["mcp_ms"] <= r["wall_ms"]
            for c in r["calls"]:
                assert c["role"] == "terra" and c["model"] == "codex/gpt-6.1-terra"
                assert c["end_ms"] >= c["start_ms"]
            if not src.exists():
                assert not r["ok"] and r["stage"] == "incomplete" and "sha256" not in r
                continue
            assert digest(src.read_bytes()) == r["sha256"]
            port = base / name / "port"
            assert exam_id(port) == expected[name]
            folder = base / mode / name
            folder.mkdir(parents=True)
            shutil.copyfile(src, folder / "modules.json")
            try:
                assert verify(port, read(src), tc, folder) == spec["modules"] * 2
                assert r["ok"]
                passed += 1
            except (ValueError, RuntimeError) as err:
                assert not r["ok"] and str(err) == r["stage"]
        out = base / "recomputed"
        export(base, data, sha, out)
        for f in ("summary.json", "runs.csv", "receipts.json"):
            assert (out / f).read_bytes() == (root / f).read_bytes(), f
    print(f"Verified {len(data)} trials, {passed} passed, summaries match.")


if __name__ == "__main__":
    os.umask(0o077)
    main()
