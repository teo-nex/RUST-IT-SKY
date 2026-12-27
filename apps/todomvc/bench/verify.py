"""Reassemble local results, test original event replay and GUI, retain portable numbers only."""

import argparse
import hashlib
import json
import shutil
import subprocess
import time
from pathlib import Path

from run import ORDER

APP = Path(__file__).resolve().parents[1]
ADAPTER = APP / "adapter.json"
SPEC = json.loads(ADAPTER.read_text())


def digest(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def validate(work, engine, label, dest):
    if label == "codex":
        # Independent main-session port has no Sky receipt.
        dest.mkdir()
        for name in SPEC["files"]:
            (dest / name).parent.mkdir(exist_ok=True, parents=True)
            shutil.copyfile(APP / name, dest / name)
        for key in SPEC["modules"]:
            shutil.copyfile(work / label / (key + ".rs"), dest / "src" / (key + ".rs"))
        row = {
            "label": label,
            "wall_ms": round(1000 * float((work / "solo.time").read_text())),
        }
    else:
        row = json.loads((work / (label + ".json")).read_text())
        folder = Path(
            (work / (label + ".log")).read_text().splitlines()[0].removeprefix("run ")
        )
        report = json.loads((folder / "report.json").read_text())
        assert row["sha256"] == report["candidate_sha256"]
        if not row["summary"]["integrated"]:
            row["failed_batches"] = {
                k: v["error"]
                for k, v in report["batches"].items()
                if v["state"] == "failed"
            }
            row["accepted"] = False
            return row
        subprocess.run(
            [engine, "assemble", folder, ADAPTER, dest], check=True, capture_output=True
        )
        for name in SPEC["modules"]:
            assert digest(dest / "src" / (name + ".rs")) == row["sha256"][name + ".rs"]
    row["core"] = {k: digest(dest / "src" / (k + ".rs")) for k in SPEC["modules"]}
    start = time.monotonic_ns()
    run = subprocess.run(
        [
            "cargo",
            "test",
            "--release",
            "--offline",
            "--locked",
            "--target-dir",
            dest.parent / "test-target",
        ],
        check=False,
        cwd=dest,
        capture_output=True,
        text=True,
    )
    row["adapter_test_ms"] = (time.monotonic_ns() - start) // 1000000
    (dest / "qa.log").write_text(run.stdout + run.stderr)
    checks = (
        "original_events",
        "tests::native_edit_cancel_and_commit",
        "tests::native_input_filter_and_clear",
    )
    # Always use a new benchmark directory. Never share outputs with the shipped app
    # or the negative control. Verify that Cargo rebuilt this candidate from source.
    assert "Compiling sky-todos" in run.stderr and str(dest) in run.stderr, run.stderr[
        -512:
    ]
    row["accepted"] = run.returncode == 0 and all(
        f"test {test} ... ok" in run.stdout for test in checks
    )
    return row


def main(args):
    out = args.out.resolve()
    out.mkdir()
    results = []
    for group, order in [
        ("default", (*ORDER, "codex")),
        ("wide", ("a1", "b1", "b2", "a2")),
    ]:
        work = args.work.resolve()
        if group == "wide":
            work = work / "wide"
        for label in order:
            row = validate(
                work, args.engine.resolve(), label, out / (group + "_" + label)
            )
            row["group"] = group
            print(group, label, row["accepted"], flush=True)
            results.append(row)
    (out / "runs.json").write_text(json.dumps(results, indent=2) + "\n")


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("engine", type=Path)
    p.add_argument("work", type=Path)
    p.add_argument("out", type=Path)
    main(p.parse_args())
