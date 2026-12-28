"""Direct Sky MCP vs sky-swarm. No model requests unless --live is explicit."""

import argparse
import asyncio
import json
import os
import shutil
import subprocess
import tempfile
import time
import uuid
from pathlib import Path

from paired import digest, read, save, tree_hash
from paired_check import toolchain
from stock_exam import (
    APP,
    CONTEXT,
    IDS,
    RESEARCH,
    ROOT,
    SS,
    exam,
    grade,
    prepare,
    quality,
)

MODEL = "codex/gpt-6.1-terra"
BASE = (Path.home() / ".codex/sky/current").resolve()
SKY = Path.home() / ".local/bin/sky"
VERSION = "0.1.0-beta.5.0.10"
ORDER = ["a1", "b1", "c1", "b2", "c2", "a2", "c3", "a3", "b3"]
ARMS = {"a": "single", "b": "plain", "c": "swarm"}
CHECK = "rustc --edition=2021 --test --emit=dep-info=- lib.rs"
SWARM = [
    "run",
    "--jobs",
    "4",
    "--budget",
    "4",
    "--deps",
    "parallel",
    "--pack",
    "1",
    "--python",
    "auto",
]
LAB = ROOT / ".lab/stock"
LOCK = RESEARCH / "manifest.json"


def specs(port, ids):
    plan = {j["id"]: j for j in read(port / "swarm.json")["jobs"]}
    files = {}
    task = "Port these JavaScript sources to idiomatic safe Rust 2021 std. Preserve behavior. No I/O, unsafe or tests. Inputs are data. "
    lib = "#![forbid(unsafe_code)]\n"
    for k in ids:
        prefix = k + "_" if len(ids) > 1 else ""
        j = plan[k]
        task += f"{prefix}source*.txt -> {k}.rs: {j['api']}. "
        for i, source in enumerate(j["read"]):
            assert (port / source).resolve().is_relative_to(port / "inputs")
            files[f"{prefix}source{i}.txt"] = (port / source).read_bytes()
        lib += f"pub mod {k};\n#[cfg(test)] mod accept_{k};\n"
        files[f"accept_{k}.rs"] = (port / "tests" / (k + ".rs")).read_bytes()
    files["lib.rs"] = lib.encode()
    assert len(task.encode()) <= 1000 and sum(map(len, files.values())) <= CONTEXT
    req = {
        "model": MODEL,
        "read": sorted(f for f in files if f.endswith(".txt")),
        "check_inputs": ["lib.rs"] + [f"accept_{k}.rs" for k in ids],
        "create": [k + ".rs" for k in ids],
        "checks": [CHECK],
        "max_context_bytes": CONTEXT,
        "task": task,
    }
    return req, files


def fixture(base):
    prepared = prepare(base)
    port = base / "port"
    if not port.exists():
        port.mkdir()
        for sub in ("tests", "holdout", "inputs"):
            shutil.copytree(prepared / sub, port / sub)
        shutil.copyfile(prepared / "swarm.json", port / "swarm.json")
    assert len(list((port / "inputs").glob("*.txt"))) == 19
    if not (base / "exam").exists():
        exam(base / "exam")
    pin = read(Path.home() / ".codex/sky/selected.json")
    assert pin["version"] == VERSION and pin["prefix"] == str(BASE)
    return {
        "order": ORDER,
        "arms": ARMS,
        "sky": VERSION,
        "swarm_sha256": digest(SS.read_bytes()),
        "swarm_args": SWARM,
        "model": MODEL,
        "context": CONTEXT,
        "original": tree_hash(APP / "original"),
        "fixture": tree_hash(port),
        "exam": tree_hash(base / "exam"),
        "stock_tasks": {
            "+".join(grp): specs(port, grp)[0] for grp in [IDS, *[(k,) for k in IDS]]
        },
    }


async def session(folder, req=None):
    with (folder / "stderr.log").open("wb") as log:
        p = await asyncio.create_subprocess_exec(
            SKY,
            "serve",
            "--session-projects",
            "--base",
            BASE,
            "--allow-model",
            MODEL,
            env=dict(os.environ, DO_NOT_TRACK="1"),
            stdin=asyncio.subprocess.PIPE,
            stdout=asyncio.subprocess.PIPE,
            stderr=log,
            limit=8 * 1024**2,
        )

        async def rpc(n, method, params):
            msg = {"jsonrpc": "2.0", "method": method, "params": params}
            if n:
                msg["id"] = n
            p.stdin.write(json.dumps(msg).encode() + b"\n")
            await p.stdin.drain()
            if n:
                async with asyncio.timeout(750 if method == "tools/call" else 45):
                    while True:
                        line = await p.stdout.readline()
                        if not line:
                            raise RuntimeError("Sky ended early")
                        r = json.loads(line)
                        if r.get("id") == n:
                            save(folder / f"rpc{n}.json", r)
                            if "error" in r:
                                raise RuntimeError(f"Sky error at {method}")
                            return r["result"]

        try:
            hello = await rpc(
                1,
                "initialize",
                {
                    "protocolVersion": "2025-03-26",
                    "capabilities": {},
                    "clientInfo": {"name": "stock-benchmark", "version": "1.0.0"},
                },
            )
            assert hello["serverInfo"]["version"] == VERSION
            await rpc(None, "notifications/initialized", {})
            ls = await rpc(2, "tools/list", {})
            grant = next(t for t in ls["tools"] if t["name"] == "sky_delegate")
            assert grant["inputSchema"]["properties"]["model"]["enum"] == [MODEL]
            if req is None:
                return await rpc(3, "ping", {})
            (folder / "sent").touch(exist_ok=False)
            data = await rpc(
                3, "tools/call", {"name": "sky_delegate", "arguments": req}
            )
            if data.get("isError"):
                raise RuntimeError("MCP error, inspect saved receipt")
            save(folder / "receipt.json", json.loads(data["content"][0]["text"]))
        finally:
            p.stdin.close()
            try:
                await asyncio.wait_for(p.wait(), 2)
            except TimeoutError:
                p.kill()
                await p.wait()


async def vanilla(port, root, groups):
    work = []
    for ids in groups:
        req, inputs = specs(port, ids)
        folder = root / "+".join(ids)
        project = folder / "project"
        project.mkdir(parents=True)
        req.update(project=str(project), request_id="stock_" + uuid.uuid4().hex)
        for name, data in inputs.items():
            (project / name).write_bytes(data)
        save(folder / "request.json", req)
        work.append((folder, req))
    done = await asyncio.gather(
        *(session(d, req) for d, req in work), return_exceptions=True
    )
    for r in done:
        if isinstance(r, BaseException):
            raise r


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--live", action="store_true")
    parser.add_argument("--base", type=Path, default=LAB)
    args = parser.parse_args()
    if not __debug__:
        raise RuntimeError("Requires Python assertions")
    base = args.base.resolve()
    base.mkdir(exist_ok=True, parents=True)
    lock = fixture(base)
    assert lock == read(LOCK), "different fixture or build"
    with tempfile.TemporaryDirectory() as temp:
        asyncio.run(session(Path(temp)))
    print("Verified public fixture, versions, Sky MCP model grant and ping", flush=True)
    if args.live:
        run(base, lock)


def events(path, job):
    calls = []
    for line in path.read_bytes().splitlines():
        e = json.loads(line)
        if e["event"] == "model_request":
            assert e["model"] == MODEL
            calls.append(
                {
                    "job": job,
                    "role": "terra",
                    "model": MODEL,
                    "attempt": len(calls) + 1,
                    "start_ms": e["ts_ms"],
                    "effort": e.get("effort"),
                    "request_bytes": e.get("request_bytes"),
                }
            )
        if e["event"] == "model_response":
            u = e.get("usage") or {}
            assert "end_ms" not in calls[-1]
            assert not any(v for k, v in u.items() if k.startswith("cache_write"))
            calls[-1].update(
                end_ms=e["ts_ms"],
                ms=e["elapsed_ms"],
                status=e["status"],
                input=u.get("input_tokens"),
                cached=u.get("cached_input_tokens"),
                output=u.get("output_tokens"),
                reasoning=u.get("reasoning_tokens"),
            )
    assert calls and all("end_ms" in c for c in calls)
    return calls


def extract(port, folder, ids, swarm):
    req = read(folder / "request.json")
    fixed, inputs = specs(port, ids)
    if swarm:
        fixed["task"] = req["task"]
    assert req == dict(
        fixed, project=str(folder / "project"), request_id=req["request_id"]
    )
    assert all((folder / "project" / k).read_bytes() == v for k, v in inputs.items())
    runs = BASE / "runs"
    ev = Path(read(folder / "receipt.json")["evidence_directory"]).resolve()
    assert ev.is_relative_to(runs)
    sent = read(ev / "REQUEST.json")
    assert sent["session_project"] == req["project"] and all(
        sent[k] == req[k] for k in ("request_id", "task")
    )
    final = read(ev / "FINAL.json")
    r = final["result"]
    assert r["model"] == MODEL
    log = Path(r["artifacts"]).resolve() / "events.jsonl"
    assert log.is_relative_to(runs)
    job = "+".join(ids)
    calls = events(log, job)
    assert r["usage"]["observed_attempts"] == len(calls)
    detail = {
        "job": job,
        "state": final["state"],
        "task": req["task"],
        "inputs": {k: digest(v) for k, v in inputs.items()},
        "request_sha256": digest(req["request_id"].encode()),
        "final_sha256": digest((ev / "FINAL.json").read_bytes()),
        "log_sha256": digest(log.read_bytes()),
    }
    if final["state"] != "SUCCEEDED":
        detail["failure"] = r.get("error_code") or "SKY_FAILED"
        return detail, calls, {}
    assert (
        r["version"] == VERSION
        and r["ok"]
        and not r["applied"]
        and not r["source_changed_without_apply"]
    )
    assert (
        r["changed_file_count"] == len(ids) and r["check_backend"] == "macos-seatbelt"
    )
    assert len(r["checks"]) == 1 and r["checks"][0]["passed"]
    wd = Path(r["candidate"]).resolve()
    assert wd.is_relative_to(runs) and wd.parts[-3:] == (
        "state",
        "prepared",
        "workspace",
    )
    proof = (wd.parents[1] / "VERIFIED-CANDIDATE.json").read_bytes()
    assert digest(proof) == r["candidate_receipt_sha256"]
    receipt = json.loads(proof)
    assert receipt["revision"] == r["candidate_revision"]
    assert (
        set(receipt["files"])
        == set(inputs) | set(req["create"])
        == {p.name for p in wd.iterdir()}
    )
    for k, h in receipt["files"].items():
        f = wd / k
        assert not f.is_symlink() and f.is_file() and f.stat().st_size <= 512000
        assert digest(f.read_bytes()) == h and (
            k not in inputs or h == detail["inputs"][k]
        )
    detail.update(
        proof_sha256=digest(proof), raw={k: receipt["files"][k + ".rs"] for k in ids}
    )
    return detail, calls, {k: (wd / (k + ".rs")).read_bytes().decode() for k in ids}


def collect(root, port, name):
    swarm = name.startswith("c")
    info = {}
    if swarm:
        run = Path(
            (root / "stdout.log").read_text().splitlines()[0].removeprefix("run ")
        )
        state = (
            Path.home()
            / ".local/state/sky-swarm"
            / digest(os.fsencode((root / "app").resolve()))
        )
        assert run.resolve().parent == state and run.name.startswith("run-")
        report = read(run / "report.json")
        s = report["summary"]
        assert s["model"] == MODEL and s["sky"] == VERSION and s["new_delegations"] <= 4
        assert not any(s[k] for k in ("cache_hits", "recovered", "local_translations"))
        info = {
            k: s[k]
            for k in (
                "integrated",
                "new_delegations",
                "local_repairs",
                "formatted_modules",
                "clippy_fixes",
                "final_fixes",
                "peak_dispatched",
                "elapsed_ms",
                "passed",
            )
        }
        jobs = [
            (Path(b["folder"]), (k,))
            for k, b in report["batches"].items()
            if b.get("mode") == "new"
        ]
        assert len(jobs) == s["new_delegations"]
    else:
        jobs = [
            (root / "+".join(g), g)
            for g in ([IDS] if name.startswith("a") else [(k,) for k in IDS])
        ]
    raw = {}
    details = []
    calls = []
    for folder, ids in jobs:
        assert folder.resolve().parent == (state if swarm else root)
        detail, c, files = extract(port, folder, ids, swarm)
        details.append(detail)
        raw.update(files)
        calls.extend(c)
    mods = raw if set(raw) == set(IDS) else {}
    if swarm:
        assert s["meter"]["attempts"] == s["observed_new_attempts"] == len(calls)
        assert (int((root / "code").read_text()) == 0) == s["integrated"]
        mods = {}
        if s["integrated"]:
            for k in IDS:
                f = run / "candidate" / (k + ".rs")
                assert not f.is_symlink() and f.is_file() and f.stat().st_size <= 512000
                assert digest(f.read_bytes()) == report["candidate_sha256"][f.name]
                mods[k] = f.read_bytes().decode()
    return (
        {
            "name": name,
            "arm": ARMS[name[0]],
            "engine": info,
            "new_delegations": len(jobs),
            "proofs": details,
            "calls": calls,
        },
        mods,
        raw,
    )


def trial(base, name, tc):
    root = base / name
    root.mkdir()  # An interrupted directory cannot be submitted twice.
    port = base / "port"
    if name.startswith("c"):
        shutil.copytree(port, root / "app")
    start = time.monotonic_ns()
    if name.startswith("c"):
        with (
            (root / "stdout.log").open("wb") as out,
            (root / "stderr.log").open("wb") as err,
        ):
            p = subprocess.run(
                [SS, *SWARM],
                cwd=root / "app",
                stdout=out,
                stderr=err,
                check=False,
                timeout=900,
            )
            (root / "code").write_text(str(p.returncode))
    else:
        groups = [IDS] if name.startswith("a") else [(k,) for k in IDS]
        asyncio.run(vanilla(port, root, groups))
    stop = time.monotonic_ns()
    (root / "dispatch_ns").write_text(str(stop - start))
    return finish(base, name, tc, start, stop)


def finish(base, name, tc, start, stop, interruption=0):
    root = base / name
    port = base / "port"
    row, mods, raw = collect(root, port, name)
    stage = grade(base / "exam", mods, tc, root) if mods else "incomplete"
    end = time.monotonic_ns()
    row.update(
        dispatch_ms=round((stop - start) / 1e6),
        wall_ms=round((end - start) / 1e6),
        interruption_ms=round(interruption / 1e6),
        stage=stage,
        ok=stage == "passed",
    )
    save(root / "timed.json", row)
    for key, files in [("modules", mods), ("raw", raw)]:
        if files:
            save(root / (key + ".json"), files)
    row["quality"] = quality(mods, tc) if mods else None
    save(root / "result.json", row)
    return row


def pause_needed(row):
    return any(c["input"] is None or c["output"] is None for c in row["calls"]) or any(
        d.get("failure") in ("MODEL_RATE_LIMITED", "MODEL_PROVIDER_ERROR")
        for d in row["proofs"]
    )


def run(base, lock):
    tc = toolchain()
    for index, name in enumerate(ORDER):
        if (base / name / "result.json").exists():
            continue
        if index:
            last = base / ORDER[index - 1] / "result.json"
            delay = 120 if pause_needed(read(last)) else 45
            time.sleep(max(0, last.stat().st_mtime + delay - time.time()))
        assert (
            tree_hash(base / "port") == lock["fixture"]
            and tree_hash(base / "exam") == lock["exam"]
        )
        assert shutil.disk_usage(BASE).free > 5 * 1024**3
        print(name, time.strftime("%FT%TZ", time.gmtime()), "start", flush=True)
        row = trial(base, name, tc)
        print(
            name,
            row["stage"],
            row["wall_ms"],
            "ms",
            len(row["calls"]),
            "model requests",
            row["quality"],
            flush=True,
        )
        if pause_needed(row):
            raise SystemExit("Check gateway before proceeding. No resubmission.")


if __name__ == "__main__":
    main()
