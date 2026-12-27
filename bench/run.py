"""Regenerate the deterministic benchmark in a private folder, with explicit spend."""

import argparse
import os
import subprocess
import sys
import tempfile
from pathlib import Path

import extra
import heavy
import tasks


def generate(suite, root):
    if suite == "heavy":
        heavy.generate(root)
    elif suite == "extra":
        extra.generate(root)
    else:
        tasks.generate(root, 8 if suite == "panel" else 64)
    (root / "suite").write_text(suite)


def different_fixture(suite, root):
    with tempfile.TemporaryDirectory() as tmp:
        expected = Path(tmp)
        generate(suite, expected)
        for src in expected.rglob("*"):
            dst = root / src.relative_to(expected)
            if dst.is_symlink() or (
                src.is_file()
                and (not dst.is_file() or src.read_bytes() != dst.read_bytes())
            ):
                return dst
    return None


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("suite", choices=["panel", "full", "extra", "heavy"])
    parser.add_argument("root", type=Path)
    parser.add_argument(
        "--bin", type=Path, default=Path.home() / ".local/bin/sky-swarm"
    )
    parser.add_argument("--jobs", type=int, default=64)
    parser.add_argument("--pack", type=int, default=1)
    parser.add_argument("--budget", type=int, default=0)
    parser.add_argument("--label", default="run")
    parser.add_argument("--deps", choices=["full", "api"], default="full")
    parser.add_argument(
        "--revise",
        action="store_true",
        help="Temporarily add Unicode operators to the heavy fixture in place.",
    )
    opts = parser.parse_args()
    if opts.revise and (opts.suite != "heavy" or not opts.root.exists()):
        parser.error("--revise needs an existing heavy fixture")
    os.umask(0o077)
    root = opts.root.resolve()
    if not opts.label.isidentifier():
        parser.error("invalid run label")
    if not root.exists():
        generate(opts.suite, root)
    elif changed := different_fixture(opts.suite, root):
        parser.error(f"fixture mismatch at {changed}, use a new directory")
    exe = opts.bin.resolve()
    cmd = [
        str(exe),
        "run",
        "--budget",
        str(opts.budget),
        "--jobs",
        str(opts.jobs),
        "--pack",
        str(opts.pack),
    ]
    if opts.deps == "api":
        cmd += ["--deps", "api"]
    with (
        (root / (opts.label + ".log")).open("x") as log,
        tempfile.TemporaryDirectory() as temp,
    ):
        restore = {}
        try:
            if opts.revise:
                revised = Path(temp)
                heavy.generate(revised, revise=True)
                for f in revised.rglob("*"):
                    if not f.is_file():
                        continue
                    target = root / f.relative_to(revised)
                    before = target.read_bytes()
                    if f.read_bytes() != before:
                        restore[target] = before
                        target.write_bytes(f.read_bytes())
            p = subprocess.run(
                cmd, cwd=root, check=False, stdout=log, stderr=subprocess.STDOUT
            )
        finally:
            for path, prior in restore.items():
                path.write_bytes(prior)
    log = (root / (opts.label + ".log")).read_text().splitlines()
    if log:
        print(log[0], log[-1], sep="\n")
    return p.returncode


if __name__ == "__main__":
    sys.exit(main())
