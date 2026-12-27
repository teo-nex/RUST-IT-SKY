"""Inject an inverted check mark in a disposable copy. The original controller must catch it."""

import argparse
import json
import shutil
import subprocess
import tempfile
from pathlib import Path


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("assembled", type=Path)
    src = parser.parse_args().assembled.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        dst = Path(tmp) / "port"
        shutil.copytree(src, dst, ignore=shutil.ignore_patterns("target", ".git"))
        bulk = dst / "src/bulk.rs"
        text = bulk.read_text()
        assert text.count("*completed = done;") == 1
        bulk.write_text(text.replace("*completed = done;", "*completed = !done;"))
        p = subprocess.run(
            [
                "cargo",
                "test",
                "--release",
                "--offline",
                "--locked",
                "--target-dir",
                Path(tmp) / "negative-target",
                "--test",
                "replay",
            ],
            check=False,
            cwd=dst,
            capture_output=True,
            text=True,
        )
        assert (
            p.returncode != 0
            and "original_events ... FAILED" in p.stdout
            and 'step 4 ["toggle",1' in p.stdout
        ), (p.stderr + p.stdout)[-800:]
        print(
            json.dumps(
                {
                    "mutant": "inverted completion flag",
                    "rejected": True,
                    "zero_based_step": 4,
                    "model_calls": 0,
                },
                indent=2,
            )
        )


if __name__ == "__main__":
    main()
