"""Public synthetic arithmetic kernel bench. Only --live authorizes new work."""

import argparse
import json
import subprocess
import time
from pathlib import Path

from client import Client


def fixture(root, count, offset):
    """Compile our source and read reference values from its own execution."""
    root.mkdir(parents=True)
    (root / "tests").mkdir()
    (root / "holdout").mkdir()
    jobs = []
    code = ["#include <stdio.h>"]
    calls = []
    for n in range(offset, offset + count):
        name = f"op{n:03}"
        k, b = 2 + n % 15, 11 + n * 3
        expression = [
            f"x * {k} + {b}",
            f"x < {b} ? {b} : x",
            f"x > {b} ? {b} : x",
            f"x * {k} - {b}",
            f"{b} - x",
            f"x < 0 ? -x + {b} : x + {b}",
            f"x < {b} ? x + {k} : x - {k}",
            f"(x + {b}) * {k}",
        ][n % 8]
        code.append(
            f"__attribute__((noinline)) int {name}(int x) {{ return {expression}; }}"
        )
        calls.append(f'printf("%d\\n", {name}(x));')
        jobs.append(
            {
                "id": name,
                "sources": [name],
                "api": f"pub fn {name}(x: i32) -> i32. Translate assembly. Domain -1000..=1000.",
            }
        )
    code.extend(["int main(void){for(int x=-1000;x<=1000;++x){", *calls, "}}"])
    (root / "kernel.c").write_text("\n".join(code) + "\n")
    subprocess.run(["cc", "-O1", "kernel.c", "-o", "kernel"], cwd=root, check=True)
    outputs = [int(i) for i in subprocess.check_output([root / "kernel"]).splitlines()]
    assert len(outputs) == count * 2001
    for i, job in enumerate(jobs):
        name = job["id"]
        f = f"crate::{name}::{name}"
        values = outputs[i::count]
        (root / "tests" / f"{name}.rs").write_text(
            "#[test] fn samples() {\n"
            + "".join(f"assert_eq!({f}({x}),{values[x + 1000]});\n" for x in (-17, 91))
            + "}\n"
        )
        (root / "holdout" / f"{name}.rs").write_text(
            "#[test] fn domain(){\n"
            + f"let values: &[i32] = &{values};\n"
            + "for (x,&v) in (-1000..=1000).zip(values) {"
            + f"assert_eq!({f}(x),v);"
            + "}}\n"
        )
    (root / "recipe.json").write_text(json.dumps({"jobs": jobs}))
    return jobs


def exercise(root, n, live, replay, local):
    project = str(root / "port")
    if not replay:
        jobs = fixture(root, n, {1: 0, 64: 1, 128: 65}[n])
    log = {}
    with Client() as c:
        log.update(client=c.model, tools=c.tools)
        print(c.model, len(c.tools), "tools", flush=True)
        if not replay:
            start = time.monotonic()
            log["staged"] = c.call(
                "swarm_prepare",
                kind="native",
                path=str(root / "kernel"),
                recipe=str(root / "recipe.json"),
                output=project,
            )
            log["prepare_ms"] = round(1000 * (time.monotonic() - start))
            analysis = json.loads((root / "port/analysis.json").read_text())
            assert sorted(analysis["functions"]) == [job["id"] for job in jobs]
            assert all(
                not f["direct_calls"]
                and not f["indirect_calls"]
                and not f["unselected_calls"]
                for f in analysis["functions"].values()
            )
        plan = log["plan"] = c.call("swarm_plan", project=project)
        print(plan, flush=True)
        assert plan["widest_layer"] == plan["holdout_modules"] == plan["modules"] == n
        if not (live or replay or local):
            return
        start = time.monotonic()
        result = c.call(
            "swarm_run",
            project=project,
            jobs=n,
            budget=n if live else 0,
            native="sky" if live else "auto",
        )
        log["tool_ms"] = round(1000 * (time.monotonic() - start))
        log.update(result)
        path = root / (
            "live.json" if live else "local.json" if local else "replay.json"
        )
        path.write_text(json.dumps(log, indent=2))
        summary = result["summary"]
        print(
            "passed",
            summary["passed"],
            "integrated",
            summary["integrated"],
            "ms",
            log["tool_ms"],
            "meter",
            summary["meter"],
            flush=True,
        )
        status = c.call("swarm_status", project=project)
        assert not status["active"] and status["summary"] == summary
        log["status_checked"] = True
        path.write_text(json.dumps(log, indent=2))
        if not summary["integrated"]:
            raise SystemExit("Incomplete. See local report before further submissions.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("root", type=Path)
    parser.add_argument("count", type=int, choices=[1, 64, 128])
    mode = parser.add_mutually_exclusive_group()
    mode.add_argument("--live", action="store_true")
    mode.add_argument("--replay", action="store_true")
    mode.add_argument("--local", action="store_true")
    args = parser.parse_args()
    exercise(args.root.resolve(), args.count, args.live, args.replay, args.local)
