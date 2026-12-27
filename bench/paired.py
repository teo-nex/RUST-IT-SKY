"""Fixed ten-pair benchmark. No live calls unless --live is supplied."""

import argparse
import hashlib
import json
import os
import shutil
import subprocess
import tempfile
import time
from pathlib import Path

import heavy
import limits
import tasks
from client import Client
from paired_agent import digest, invoke, request

PANEL = [
    ("native-a", 12, 200, []),
    ("native-b", 12, 212, []),
    ("mix-a", 8, 224, [0, 7, 31, 51]),
    ("mix-b", 8, 232, [3, 20, 36, 60]),
    ("arrays", 0, 0, [2, 12, 16, 19, 23, 26]),
    ("text", 0, 0, [32, 37, 42, 45, 47, 50]),
    ("accounts", 0, 0, None),
    ("formula", 0, 0, None),
    ("routes", 0, 0, None),
    ("rooms", 0, 0, None),
]
RULES = (Path(__file__).resolve().parents[1] / "src/check.rs").read_text()


def read(path):
    return json.loads(path.read_bytes())


def save(path, data):
    tmp = path.with_suffix(".pending")
    tmp.write_text(json.dumps(data, indent=2, ensure_ascii=False) + "\n")
    tmp.replace(path)


def tree_hash(root):
    h = hashlib.sha256()
    for path in sorted(root.rglob("*")):
        if path.is_file():
            h.update(
                str(path.relative_to(root)).encode()
                + b"\0"
                + digest(path.read_bytes()).encode()
            )
    return h.hexdigest()


def prepare(base, client):
    base.mkdir(parents=True)
    heavy.generate(base / "hard")
    tasks.generate(base / "small", 64)
    manifest = []
    for i, (name, nn, offset, pick) in enumerate(PANEL):
        root = base / name
        project = root / "port"
        if nn:
            native = limits.fixture(root, nn, offset)
            if client is None:
                # Offline grading needs only the independent exam and module IDs.
                for folder in ("tests", "holdout"):
                    shutil.copytree(root / folder, project / folder)
                (project / "inputs").mkdir()
                jobs = [{"id": j["id"]} for j in native]
            else:
                client.call(
                    "swarm_prepare",
                    kind="native",
                    path=str(root / "kernel"),
                    recipe=str(root / "recipe.json"),
                    output=str(project),
                )
                jobs = read(project / "swarm.json")["jobs"]
        else:
            for d in ("inputs", "tests", "holdout"):
                (project / d).mkdir(parents=True)
            jobs = []
        library = base / ("hard" if pick is None else "small")
        indices = range((i - 6) * 3, (i - 5) * 3) if pick is None else pick
        python = read(library / "swarm.json")["jobs"]
        checks = nn * 2001
        for ix in indices:
            j = python[ix]
            mod = j["id"]
            checks += read(library / "counts.json")[mod] + 2
            jobs.append(j)
            for path in [*j["read"], f"tests/{mod}.rs", f"holdout/{mod}.rs"]:
                shutil.copyfile(library / path, project / path)
        save(project / "swarm.json", {"jobs": jobs})
        if client is not None:
            plan = client.call("swarm_plan", project=str(project))
            assert plan["modules"] == plan["holdout_modules"] == len(jobs)
        manifest.append(
            {
                "name": name,
                "order": ["solo", "swarm"] if i % 2 == 0 else ["swarm", "solo"],
                "budget": len(jobs) - nn,
                "native_count": nn,
                "modules": len(jobs),
                "checks": checks,
                "fixture": tree_hash(project),
            }
        )
    assert sum(m["budget"] for m in manifest) == 32
    save(base / "panel.json", manifest)


def policy(name):
    return RULES.split(f'const {name}: &str = r#"', 1)[1].split('"#;', 1)[0]


def verify(project, modules, tc, where):
    names = [j["id"] for j in read(project / "swarm.json")["jobs"]]
    if set(modules) != set(names):
        raise ValueError("module inventory")
    for value in modules.values():
        if not isinstance(value, str) or not 1 <= len(value.encode()) <= 512000:
            raise ValueError("bad source size")
    # Build modules without test files in scope. Execute only an independent test crate.
    with tempfile.TemporaryDirectory(dir=project.parent) as tmp:
        wd = Path(tmp).resolve()
        cmd = ["/usr/bin/sandbox-exec"]
        build = [
            *cmd,
            "-D",
            f"TC={tc}",
            "-D",
            f"OUT={wd}",
            "-p",
            policy("BUILD"),
            tc / "bin/rustc",
            "--sysroot",
            tc,
            "--edition=2021",
        ]

        def run(args, phase):
            env = {"PATH": "/usr/bin:/bin", "HOME": str(wd), "TMPDIR": str(wd)}
            with (where / (phase + ".log")).open("wb") as f:
                out = subprocess.run(
                    args,
                    cwd=wd,
                    check=False,
                    env=env,
                    stdout=f,
                    stderr=subprocess.STDOUT,
                    timeout=60,
                )
            if out.returncode:
                raise RuntimeError(phase)
            return (where / (phase + ".log")).read_text(errors="replace")

        for mod in names:
            (wd / f"{mod}.rs").write_text(modules[mod])
        (wd / "lib.rs").write_text(
            "#![forbid(unsafe_code)]\n" + "".join(f"pub mod {m};\n" for m in names)
        )
        run(
            [
                *build,
                "--crate-type=rlib",
                "--crate-name",
                "port",
                "lib.rs",
                "-o",
                "libport.rlib",
            ],
            "compile",
        )
        test = "#![forbid(unsafe_code)]\npub use port::*;\n"
        for prefix in ("tests", "holdout"):
            for m in names:
                src = (project / prefix / f"{m}.rs").read_text()
                test += f"mod {prefix}_{m} {{\n{src}\n}}\n"
        (wd / "check.rs").write_text(test)
        run(
            [
                *build,
                "--test",
                "check.rs",
                "--extern",
                "port=libport.rlib",
                "-o",
                "grade",
            ],
            "test_build",
        )
        output = run(
            [
                *cmd,
                "-D",
                f"BIN={wd / 'grade'}",
                "-p",
                policy("TEST"),
                wd / "grade",
                "--test-threads=1",
                "--include-ignored",
            ],
            "oracle",
        )
        passed = [
            s
            for s in output.splitlines()
            if s.startswith("test ") and s.endswith(" ... ok")
        ]
        if not all(
            any(s.startswith(f"test {p}_{m}::") for s in passed)
            for p in ("tests", "holdout")
            for m in names
        ):
            raise RuntimeError("incomplete test inventory")
        return len(passed)


def attempt(base, spec, arm, client, tc):
    root = base / spec["name"]
    dest = root / arm
    if (dest / "result.json").exists():
        return read(dest / "result.json")
    dest.mkdir()  # No replay of interrupted requests.
    project = root / "port"
    if tree_hash(project) != spec["fixture"]:
        raise RuntimeError("fixture changed")
    jobs = [
        {
            "id": j["id"],
            "api": j["api"],
            "deps": j.get("deps", []),
            "source": (project / j["read"][0]).read_text(),
        }
        for j in read(project / "swarm.json")["jobs"]
    ]
    payload = request(jobs, arm, spec["budget"])
    row = {
        "name": spec["name"],
        "arm": arm,
        "fixture": spec["fixture"],
        "ok": False,
        "parent": {},
        "stage": "parent",
    }
    start = time.monotonic()
    try:
        args = invoke(payload, row["parent"])
        save(dest / "parent.json", row["parent"])
        row["stage"] = "tool"
        if arm == "solo":
            modules = args
        else:
            if args != {
                "project": "fixture",
                "jobs": len(jobs),
                "budget": spec["budget"],
            }:
                raise RuntimeError("invalid bounded delegation")
            args["project"] = str(project)
            data = client.call("swarm_run", **args)
            save(dest / "tool.json", data)
            summary = data["summary"]
            row["engine_ms"] = summary["elapsed_ms"]
            if not summary["integrated"]:
                raise RuntimeError("incomplete swarm")
            modules = {
                j["id"]: (Path(data["candidate"]) / (j["id"] + ".rs")).read_text()
                for j in jobs
            }
        save(dest / "modules.json", modules)
        row["stage"] = "exam"
        exam = time.monotonic()
        row["tests"] = verify(project, modules, tc, dest)
        row.update(
            ok=True, stage="passed", exam_ms=round((time.monotonic() - exam) * 1000)
        )
    except (
        RuntimeError,
        ValueError,
        OSError,
        KeyError,
        TypeError,
        subprocess.SubprocessError,
    ) as exc:
        row["error"] = str(exc)[:180]
    row["wall_ms"] = round((time.monotonic() - start) * 1000)
    save(dest / "result.json", row)
    print(
        row["name"],
        arm,
        row["stage"],
        row.get("error", "")[:70],
        row["wall_ms"],
        flush=True,
    )
    return row


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base", type=Path)
    parser.add_argument("--live", action="store_true")
    args = parser.parse_args()
    base = args.base.resolve()
    tc = Path(
        subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    ).resolve()
    with Client() as client:
        if not (base / "panel.json").exists():
            prepare(base, client)
        panel = read(base / "panel.json")
        if not args.live:
            return
        frozen = Path(__file__).resolve().parents[1] / "research/paired/panel.json"
        if panel != read(frozen):
            raise SystemExit("fixture mismatch with registered study")
        for spec in panel:
            for arm in spec["order"]:
                row = attempt(base, spec, arm, client, tc)
                if row["stage"] == "parent" or row.get("error", "").startswith(
                    "invalid bounded"
                ):
                    raise SystemExit("inspect parent before continuing")
                if arm == "swarm":
                    result = read(base / spec["name"] / arm / "tool.json")
                    report = read(Path(result["report"]))
                    if any(
                        "429" in str(r.get("error", ""))
                        for r in report["batches"].values()
                    ):
                        raise SystemExit("rate limited")
                    if report["summary"]["meter"]["coverage_gaps"]:
                        raise SystemExit("missing cost data")
                if row["stage"] == "exam" and row.get("error") == "test_build":
                    raise SystemExit("inspect independent exam")


if __name__ == "__main__":
    os.umask(0o077)
    main()
