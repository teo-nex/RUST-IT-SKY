"""Reproduce the recorded grades from synthetic sources, without agents or MCP."""

import argparse
import tempfile
from pathlib import Path

from paired import digest, prepare, read, save, tree_hash, verify
from paired_check import toolchain
from paired_score import validate

DATA = Path(__file__).resolve().parents[1] / "research/paired"


def exam_id(project):
    return {f: tree_hash(project / f) for f in ("tests", "holdout")}


def export(base, dest, pairs):
    # Only export synthetic module text, never raw replies or application logs.
    dest.mkdir(parents=True, exist_ok=False)
    hashes = {}
    for pair in pairs:
        task = pair["spec"]["name"]
        project = base / task / "port"
        assert tree_hash(project) == pair["spec"]["fixture"]
        hashes[task] = exam_id(project)
        for arm in pair["spec"]["order"]:
            where = base / task / arm / "modules.json"
            if pair[arm]["source_sha256"] is not None:
                buf = where.read_bytes()
                assert digest(buf) == pair[arm]["source_sha256"]
                (dest / f"{task}-{arm}.json").write_bytes(buf)
    save(dest / "exams.json", hashes)


def replay(base, dest, pairs):
    prepare(base, None)
    tc = toolchain()
    hashes = read(dest / "exams.json")
    rows = []
    for pair in pairs:
        spec = pair["spec"]
        task = spec["name"]
        project = base / task / "port"
        assert exam_id(project) == hashes[task]
        for arm in spec["order"]:
            entry = pair[arm]
            source = dest / f"{task}-{arm}.json"
            if entry["source_sha256"] is None:
                assert not entry["ok"] and not source.exists()
                grade = "not_delivered"
            else:
                assert digest(source.read_bytes()) == entry["source_sha256"]
                where = base / task / arm
                where.mkdir()
                try:
                    passed = verify(project, read(source), tc, where)
                    assert passed == 2 * spec["modules"]
                    grade = "passed"
                except (ValueError, RuntimeError) as err:
                    grade = str(err)
                assert grade == entry.get("error", "passed"), (task, arm, grade)
            rows.append({"task": task, "arm": arm, "exam": grade, "match": True})
    assert rows == read(DATA / "regrade.json")
    print(f"Matched {len(rows)} recorded grades. No API calls.")


if __name__ == "__main__":
    ap = argparse.ArgumentParser()
    ap.add_argument("--export", type=Path)
    args = ap.parse_args()
    pairs = read(DATA / "receipts.json")
    validate(pairs, read(DATA / "panel.json"))
    if args.export:
        export(args.export, DATA / "candidates", pairs)
    else:
        with tempfile.TemporaryDirectory() as work:
            replay(Path(work) / "cases", DATA / "candidates", pairs)
