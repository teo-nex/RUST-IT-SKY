"""Reassemble *only our own trusted* local arithmetic fixture and compare stdout."""

import argparse
import hashlib
import json
import subprocess
import tempfile
from pathlib import Path

from client import Client


def verify(root, live):
    row = json.loads((root / ("live.json" if live else "local.json")).read_bytes())
    summary = row["summary"]
    assert summary["integrated"] and summary["total"] == 128 and not summary["clippy"]
    if live:
        assert summary["new_delegations"] == 128
    else:
        assert summary["local_translations"] == 128 and summary["new_delegations"] == 0
    names = [f"op{n:03}" for n in range(65, 193)]
    with tempfile.TemporaryDirectory(dir=root) as tmp:
        base = Path(tmp)
        spec = {"files": ["Cargo.toml", "src/main.rs"], "modules": names}
        (base / "adapter.json").write_text(json.dumps(spec))
        (base / "Cargo.toml").write_text(
            '[package]\nname="kernel"\nversion="0.1.0"\nedition="2021"\n'
        )
        (base / "src").mkdir()
        code = [
            "#![forbid(unsafe_code)]",
            *[f"mod {name};" for name in names],
            "fn main() { for x in -1000..=1000 {",
        ]
        code.extend(f'println!("{{}}", {name}::{name}(x));' for name in names)
        code.append("}}")
        (base / "src/main.rs").write_text("\n".join(code) + "\n")
        dest = base / "assembled"
        with Client() as c:
            response = c.call(
                "swarm_assemble",
                run=summary["run"],
                adapter=str(base / "adapter.json"),
                output=str(dest),
            )
            assert response["model_calls"] == 0 and response["built"] is False
        # Keep the same macOS compiler and runtime restrictions as the engine.
        rules = (Path(__file__).resolve().parents[1] / "src/check.rs").read_text()

        def policy(name):
            return rules.split(f'const {name}: &str = r#"', 1)[1].split('"#;', 1)[0]

        tc = Path(
            subprocess.check_output(["rustc", "--print", "sysroot"], text=True).strip()
        ).resolve()
        cmd = ["/usr/bin/sandbox-exec"]
        env = {"PATH": "/usr/bin:/bin", "HOME": str(dest), "TMPDIR": str(dest)}
        subprocess.run(
            [
                *cmd,
                "-D",
                f"TC={tc}",
                "-D",
                f"OUT={dest}",
                "-p",
                policy("BUILD"),
                tc / "bin/rustc",
                "--sysroot",
                tc,
                "--edition=2021",
                "-Dwarnings",
                "src/main.rs",
                "-o",
                "port",
            ],
            cwd=dest,
            env=env,
            check=True,
            timeout=60,
        )

        def execute(binary):
            return subprocess.check_output(
                [*cmd, "-D", f"BIN={binary}", "-p", policy("TEST"), binary],
                cwd=dest,
                env=env,
                timeout=15,
            )

        reference = execute(root / "kernel")
        result = execute(dest / "port")
        assert reference == result and len(result.splitlines()) == 128 * 2001
        print(
            json.dumps(
                {
                    "modules": 128,
                    "stdout_bytes": len(result),
                    "lines": len(result.splitlines()),
                    "equal": True,
                    "sha256": hashlib.sha256(result).hexdigest(),
                },
                indent=2,
            )
        )


if __name__ == "__main__":
    parser = argparse.ArgumentParser()
    parser.add_argument("trusted_fixture", type=Path)
    parser.add_argument("--live-results", action="store_true")
    args = parser.parse_args()
    verify(args.trusted_fixture.resolve(), args.live_results)
