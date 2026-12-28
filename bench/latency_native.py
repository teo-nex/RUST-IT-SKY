"""Alternate two local binaries on the same supported 128-function panel."""

import argparse
import json
import shutil
import statistics
import subprocess
import time
from pathlib import Path

from paired import digest, read, save, tree_hash


def main():
    parser = argparse.ArgumentParser()
    for arg in ("source", "old", "new", "work", "output"):
        parser.add_argument(arg, type=Path)
    args = parser.parse_args()
    args.work.mkdir(parents=True)
    data = read(Path(__file__).resolve().parents[1] / "research/paired/legacy.json")
    fixture = data[0]["fixture"]
    assert tree_hash(args.source) == fixture
    rows = []
    for n, order in enumerate(["AB", "BA", "AB", "BA"]):
        for arm in order:
            root = args.work / f"{n}-{arm}"
            shutil.copytree(args.source, root)
            assert tree_hash(root) == fixture
            exe = (args.old if arm == "A" else args.new).resolve()
            start = time.monotonic()
            out = subprocess.run(
                [exe, "run", "--budget", "0", "--jobs", "128"],
                cwd=root,
                stdout=subprocess.PIPE,
                stderr=subprocess.PIPE,
                timeout=140,
                check=True,
            )
            wall = round(1000 * (time.monotonic() - start))
            s = json.loads(out.stdout.splitlines()[-1])
            r = read(Path(s["run"]) / "report.json")
            assert (
                s["passed"] == s["total"] == s["local_translations"] == 128
                and s["integrated"]
            )
            assert (
                not s["clippy"]
                and s["meter"]["attempts"]
                == s["cache_hits"]
                == s["new_delegations"]
                == 0
            )
            assert bool(s.get("local_group_check")) == (arm == "B")
            for name, sha in r["candidate_sha256"].items():
                assert digest((Path(s["run"]) / "candidate" / name).read_bytes()) == sha
            candidate = digest(
                json.dumps(r["candidate_sha256"], sort_keys=True).encode()
            )
            assert candidate == data[2]["candidate"]
            rows.append(
                {
                    "pair": n + 1,
                    "arm": arm,
                    "wall_ms": wall,
                    "engine_ms": s["elapsed_ms"],
                    "passed": s["passed"],
                    "calls": 0,
                    "candidate": candidate,
                }
            )
            print(arm, wall, flush=True)
    a, b = [
        statistics.median(r["wall_ms"] for r in rows if r["arm"] == arm) for arm in "AB"
    ]
    save(
        args.output,
        {
            "fixture": fixture,
            "binary_sha256": [digest(p.read_bytes()) for p in (args.old, args.new)],
            "rows": rows,
            "old_median_ms": a,
            "new_median_ms": b,
            "speedup": a / b,
        },
    )


if __name__ == "__main__":
    main()
