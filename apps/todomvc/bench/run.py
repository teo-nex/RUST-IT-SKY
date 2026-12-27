"""One fixed series of Sky trials. Requires explicit permission to spend the bounded budget."""

import argparse
import hashlib
import json
import shutil
import subprocess
import time
from pathlib import Path

ARMS = {"a": (1, 4, 1), "b": (4, 1, 4), "c": (1, 1, 4)}
ORDER = ("a1", "b1", "c1", "c2", "b2", "a2")


def run(exe, base, label):
    n, pack, limit = ARMS[label[0]]
    dst = base / label
    shutil.copytree(base / "prepared", dst)
    before = time.monotonic_ns()
    proc = subprocess.run(
        [exe, "run", "--budget", str(limit), "--pack", str(pack), "--jobs", str(n)],
        check=False,
        cwd=dst,
        capture_output=True,
        text=True,
    )
    wall = (time.monotonic_ns() - before) // 1_000_000
    (base / (label + ".log")).write_text(proc.stdout + proc.stderr)
    first = proc.stdout.splitlines()[0] if proc.stdout else ""
    if not first.startswith("run "):
        raise RuntimeError(f"No report for {label}, see local log")
    folder = Path(first[4:])
    report = json.loads((folder / "report.json").read_text())
    summary = report["summary"].copy()
    summary.pop("run")
    err = summary.pop("error", None)
    if err:
        summary["error"] = (
            "incomplete" if err == "incomplete modules" else "integration"
        )
    assert summary["model"] == "codex/gpt-6.1-terra" and not summary["cache_hits"]
    assert summary["new_delegations"] <= limit and not summary["recovered"]
    assert summary["integrated"] == (proc.returncode == 0)
    calls = []
    states = {}
    for key, row in report["batches"].items():
        states[key] = row["state"]
        for call in row.get("attempts", []):
            calls.append(
                dict(
                    batch=key,
                    **{
                        k: call.get(k)
                        for k in (
                            "start_ms",
                            "end_ms",
                            "elapsed_ms",
                            "api_usd_est",
                            "usage",
                        )
                    },
                )
            )
    if summary["integrated"]:
        for name, digest in report["candidate_sha256"].items():
            file = folder / "candidate" / name
            assert hashlib.sha256(file.read_bytes()).hexdigest() == digest
        shutil.copytree(folder / "candidate", base / ("port_" + label))
    result = {
        "label": label,
        "wall_ms": wall,
        "summary": summary,
        "states": states,
        "calls": calls,
        "sha256": report["candidate_sha256"],
    }
    (base / (label + ".json")).write_text(json.dumps(result, indent=2) + "\n")
    print(label, wall, states, summary["meter"]["api_usd_est"], flush=True)
    return result


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("engine", type=Path)
    p.add_argument("work", type=Path)
    p.add_argument("--budget", type=int, required=True, choices=[10, 18])
    a = p.parse_args()
    if a.budget == 10:
        spec = json.loads((a.work / "prepared/swarm.json").read_text())
        assert all(j["context"] == 65536 for j in spec["jobs"])
    for label in ORDER if a.budget == 18 else ("a1", "b1", "b2", "a2"):
        result = run(a.engine.resolve(), a.work.resolve(), label)
        if not result["calls"] or result["summary"]["meter"]["coverage_gaps"]:
            raise SystemExit("Stopped on missing accounting. Inspect the local report.")
