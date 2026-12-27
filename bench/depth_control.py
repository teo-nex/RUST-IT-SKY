"""Tester-only change. The old implementation must fail an updated local requirement."""

import argparse
import fcntl
import json
import subprocess
from pathlib import Path

from depth import EXTRA, different_fixture, temporary_edits


def control(root, label, exe):
    if not label.isidentifier():
        raise ValueError(label)
    name = "holdout/arrivals.rs"
    fixture = json.dumps(EXTRA[2][2])
    witness = f"""#[test]
fn evening_transfer() {{
    let times = crate::arrivals::arrivals({fixture});
    assert_eq!(times[0].1, 19*60+2);
}}
"""
    patch = {name: (root / name).read_text() + witness}
    with (root / ".depth.lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        if changed := different_fixture("heavy", root):
            raise ValueError(changed)
        rows = []
        for step, edits in [("new_rule", {name: patch[name]}), ("restored", {})]:
            path = root / f"{label}_{step}.log"
            with path.open("x") as out, temporary_edits(root, edits):
                process = subprocess.run(
                    [str(exe), "run", "--budget", "0", "--deps", "api", "--jobs", "4"],
                    cwd=root,
                    stdout=out,
                    stderr=subprocess.STDOUT,
                    check=False,
                )
            folder = Path(path.read_text().splitlines()[0][4:])
            r = json.loads((folder / "report.json").read_text())
            s = r["summary"]
            job = r["batches"]["arrivals"]
            good = step == "restored"
            if not (
                s["integrated"] == good
                and (process.returncode == 0) == good
                and (folder / "candidate").exists() == good
                and job["mode"] == "cache"
                and s["meter"]["attempts"] == 0
                and (
                    good
                    or (
                        job["state"] == "failed"
                        and job["stage"] == "rust_tests"
                        and all(
                            v in job.get("error", "")
                            for v in ("evening_transfer", "1107", "1142")
                        )
                    )
                )
            ):
                raise ValueError(f"{step} control failed")
            rows.append(
                {
                    "case": step,
                    "mismatch_minutes": [1107, 1142] if not good else None,
                    "passed": s["passed"],
                    "total": s["total"],
                    "integrated": s["integrated"],
                    "candidate": (folder / "candidate").exists(),
                    "mode": job["mode"],
                    "stage": job["stage"],
                    "model_calls": s["meter"]["attempts"],
                    "blocked": [
                        name
                        for name, j in r["batches"].items()
                        if j["state"] == "blocked"
                    ],
                }
            )
        if changed := different_fixture("heavy", root):
            raise ValueError(changed)
        return rows


if __name__ == "__main__":
    p = argparse.ArgumentParser()
    p.add_argument("root", type=Path)
    p.add_argument("--label", required=True)
    args = p.parse_args()
    print(
        json.dumps(
            control(
                args.root.resolve(), args.label, Path.home() / ".local/bin/sky-swarm"
            ),
            indent=2,
        )
    )
