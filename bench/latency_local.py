"""Fresh Codex MCP verification with zero model budget. macOS only."""

import argparse
import json
import random
import shutil
import tempfile
import time
from pathlib import Path

from client import Client
from latency import PANEL
from paired import digest, prepare, read, save, tree_hash, verify
from paired_check import toolchain


def fresh(path):
    # Independent synthetic functions, not drawn from the 64-task generator.
    # Only the constant expressions in this file are used to make Python oracles.
    rng = random.Random(632866)
    bound = [-9999, -97, -1, 0, 1, 71, 9999] + [
        rng.randint(-9999, 9999) for _ in range(90)
    ]
    seq = [[], [0], [-(2**31), 2**31 - 1], [-1, 0, -1, 0, 2**31 - 1]] + [
        [rng.randint(-11, 11) for _ in range(rng.randrange(24))] for _ in range(93)
    ]
    chars = list("αaéе 中🇬🇪🦊0.-\u001d\t\n\u0301\u2007")
    text = ["", "a", "a\u0301", "a\u001db"] + [
        "".join(rng.choices(chars, k=rng.randrange(28))) for _ in range(93)
    ]
    tests = [
        ("adjust", "i64", "i64", "max(-50, min(70, (v-113)//13))", bound),
        ("weighted", "i64", "i64", "v*5 if v%11 else -v//19", bound),
        ("around", "i64", "bool", "-27<=v<32 or (v-8)%33==3", bound),
        ("revise", "i64", "i64", "int(str(abs(v+9))[::-1])+19", bound),
        (
            "spread",
            "&[i32]",
            "Vec<i64>",
            "[b*3-a for a,b in zip(v[::2],v[1::2]) if b!=a]",
            seq,
        ),
        (
            "later",
            "&[i32]",
            "i64",
            "next((j for j in reversed(range(2,len(v)-1)) if v[j-2]+v[j]>v[j+1]),-8)",
            seq,
        ),
        ("third", "&[i32]", "i64", "sorted(v)[len(v)//3] if v else -7", seq),
        (
            "pairs",
            "&[i32]",
            "usize",
            "sum(p+q<=6 for k,p in enumerate(v) for q in v[k+3:])",
            seq,
        ),
        (
            "edges",
            "&[i32]",
            "usize",
            "sum(p<=q<r for p,q,r in zip(v,v[1:],v[2:]))",
            seq,
        ),
        ("parts", "&str", "String", "v[2:-2:3]+v[:1]", text),
        ("tally", "&str", "i64", "sum(map(ord,v[1::3]))", text),
        ("names", "&str", "String", "'~'.join(reversed(v.split()))", text),
    ]
    for sub in ("tests", "holdout", "inputs"):
        (path / sub).mkdir(parents=True)
    jobs = []

    def literal(item):
        if isinstance(item, str):
            return '"' + "".join(f"\\u{{{ord(c):x}}}" for c in item) + '"'
        if isinstance(item, list):
            return "&" + str(item)
        return str(item).lower()

    for name, typ, out, expr, inputs in tests:
        src = f"def {name}(v):\n    return {expr}\n"
        ns = {}
        exec(src, ns)  # noqa: S102 - in-file synthetic reference expressions only
        file = f"inputs/{name}.py"
        api = f"pub fn {name}(v: {typ}) -> {out}"
        if typ == "i64":
            api += " for -9999..=9999"
        if typ == "&[i32]":
            api += " for 0..=23 elements, full i32 range"
        jobs.append({"id": name, "api": api, "read": [file]})
        (path / file).write_text(src)
        for folder, values in (("tests", inputs[:2]), ("holdout", inputs[2:])):
            lines = ["#[test] fn check() {"]
            for x in values:
                result = ns[name](x)
                value = (
                    "vec!" + str(result)
                    if isinstance(result, list)
                    else literal(result)
                )
                lines.append(
                    f"assert_eq!(crate::{name}::{name}({literal(x)}),{value});"
                )
            (path / folder / (name + ".rs")).write_text("\n".join(lines) + "\n}\n")
    save(path / "swarm.json", {"jobs": jobs})
    return sum(len(t[-1]) for t in tests)


def run(c, root, name, port, checks, tc):
    plan = c.call("swarm_plan", project=str(port))
    assert plan["parallel_ready"] and plan["parallel_default_jobs"] == 3
    start = time.monotonic()
    result = c.call(
        "swarm_run", project=str(port), budget=0, python="auto", deps="parallel"
    )
    ms = round(1000 * (time.monotonic() - start))
    summary = result["summary"]
    assert (
        summary["meter"]["attempts"]
        == summary["new_delegations"]
        == summary["cache_hits"]
        == summary["reserved"]
        == summary["recovered"]
        == 0
    )
    assert summary["jobs"] == 3
    assert summary["integrated"] and not summary["clippy"], (
        name,
        summary["passed"],
        summary["clippy"],
        result.get("first_failures"),
    )
    assert summary["local_translations"] == summary["total"] == summary["passed"]
    out = root / (name + "-exam")
    out.mkdir()
    report = read(Path(result["report"]))
    modules = {}
    for job in read(port / "swarm.json")["jobs"]:
        key = job["id"]
        f = key + ".rs"
        buf = (Path(result["candidate"]) / f).read_bytes()
        assert digest(buf) == report["candidate_sha256"][f]
        modules[key] = buf.decode()
    assert verify(port, modules, tc, out) == len(modules) * 2
    total = round(1000 * (time.monotonic() - start))
    print(name, len(modules), ms, total, checks, flush=True)
    return {
        "task": name,
        "fixture": tree_hash(port),
        "modules": len(modules),
        "python": summary["local_python"],
        "model_calls": 0,
        "group_check": summary["local_group_check"],
        "mcp_ms": ms,
        "wall_including_exam_ms": total,
        "tests_passed": len(modules) * 2,
        "checks": checks,
        "candidate": digest(
            json.dumps(report["candidate_sha256"], sort_keys=True).encode()
        ),
    }


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("output", type=Path)
    parser.add_argument("--binary", type=Path)
    args = parser.parse_args()
    binary = args.binary or Path.home() / ".local/bin/sky-swarm"
    tc = toolchain()
    with tempfile.TemporaryDirectory() as work, Client(args.binary) as c:
        base = Path(work).resolve() / "cases"
        prepare(base, c)
        assert read(base / "panel.json") == PANEL
        rows = []
        for spec in PANEL[:6]:
            name = spec["name"]
            rows.append(run(c, base, name, base / name / "port", spec["checks"], tc))
        more = base / "other"
        count = fresh(more)
        rows.append(run(c, base, "other", more, count, tc))
        small = base / "small"
        s = c.call(
            "swarm_run", project=str(small), budget=0, python="auto", deps="parallel"
        )["summary"]
        assert (
            s["total"] == 64
            and s["meter"]["attempts"] == s["reserved"] == s["new_delegations"] == 0
        )
        # Independently integrate just the accepted subset in another clean project.
        subset = base / "subset"
        report = read(Path(s["run"]) / "report.json")
        batch = report["batches"]
        jobs = [
            j
            for j in read(small / "swarm.json")["jobs"]
            if batch[j["id"]]["state"] == "passed"
        ]
        assert len(jobs) == s["passed"] == s["local_python"]
        counts = read(small / "counts.json")
        checks = 0
        for j in jobs:
            k = j["id"]
            checks += counts[k] + 2
            for path in [*j["read"], f"tests/{k}.rs", f"holdout/{k}.rs"]:
                (subset / path).parent.mkdir(exist_ok=True, parents=True)
                shutil.copyfile(small / path, subset / path)
        save(subset / "swarm.json", {"jobs": jobs})
        rows.append(run(c, base, "subset", subset, checks, tc))
        save(
            args.output,
            {
                "binary_sha256": digest(binary.read_bytes()),
                "rows": rows,
                "scan": {
                    "total": s["total"],
                    "passed": s["passed"],
                    "integrated": s["integrated"],
                    "calls": 0,
                    "untranslated": sorted(
                        k for k in batch if batch[k]["state"] != "passed"
                    ),
                },
            },
        )


if __name__ == "__main__":
    main()
