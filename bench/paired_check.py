"""Regrade saved Rust modules in isolation. Never requests a model."""

import argparse
import json
import subprocess
from pathlib import Path

from paired import digest, read, save, tree_hash, verify


def toolchain():
    return Path(
        subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
    ).resolve()


def legacy(root, work):
    tc = toolchain()
    out = []
    for label, folder, row in [
        ("sky", "fresh128", "live"),
        ("replay", "fresh128", "replay"),
        ("local", "clean128", "local"),
    ]:
        directory = root / folder
        data = read(directory / (row + ".json"))
        report = read(Path(data["report"]))
        summary = report["summary"]
        assert summary["total"] == summary["passed"] == 128 and summary["integrated"]
        assert not summary["clippy"] and summary["local_modules_with_holdout"] == 128
        project = directory / "port"
        modules = {}
        for job in read(project / "swarm.json")["jobs"]:
            name = job["id"]
            src = (Path(data["candidate"]) / (name + ".rs")).read_bytes()
            assert digest(src) == report["candidate_sha256"][name + ".rs"]
            modules[name] = src.decode()
        dest = work / label
        dest.mkdir(exist_ok=True, parents=True)
        passed = verify(project, modules, tc, dest)
        assert passed == 256
        out.append(
            {
                "arm": label,
                "binary": digest((directory / "kernel").read_bytes()),
                "fixture": tree_hash(project),
                "candidate": digest(
                    json.dumps(report["candidate_sha256"], sort_keys=True).encode()
                ),
                "exam_tests": passed,
                "tool_ms": data["tool_ms"],
                "prep_ms": data.get("prepare_ms"),
                "delegations": summary["new_delegations"],
                "local": summary.get("local_translations", 0),
                "cache_hits": summary["cache_hits"],
                "attempts": summary["meter"]["attempts"],
                "usd": round(summary["meter"]["api_usd_est"], 9),
            }
        )
    assert len({r["binary"] for r in out}) == len({r["fixture"] for r in out}) == 1
    assert out[0]["candidate"] == out[1]["candidate"]
    assert out[0]["delegations"] == out[1]["cache_hits"] == out[2]["local"] == 128
    return out


def regrade(base, work):
    rows = []
    tc = toolchain()
    for spec in read(base / "panel.json"):
        root = base / spec["name"]
        assert tree_hash(root / "port") == spec["fixture"]
        for arm in spec["order"]:
            where = root / arm
            r = read(where / "result.json")
            status = "not_delivered"
            if (where / "modules.json").exists():
                dest = work / spec["name"] / arm
                dest.mkdir(parents=True, exist_ok=True)
                try:
                    count = verify(
                        root / "port", read(where / "modules.json"), tc, dest
                    )
                    assert count == 2 * spec["modules"]
                    status = "passed"
                except (RuntimeError, ValueError) as e:
                    status = str(e)
            assert r["ok"] == (status == "passed")
            rows.append(
                {"task": spec["name"], "arm": arm, "exam": status, "match": True}
            )
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("base", type=Path)
    parser.add_argument("output", type=Path)
    parser.add_argument("--legacy", action="store_true")
    args = parser.parse_args()
    base = args.base.resolve()
    func = legacy if args.legacy else regrade
    save(args.output, func(base, base / "exam"))
