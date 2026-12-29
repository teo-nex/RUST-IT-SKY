"""Install the local release and skill, adding only our own Codex stdio server."""

import argparse
import json
import os
import shutil
import subprocess
import tempfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[1]


def install(source, dest):
    dest.parent.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(dir=dest.parent) as tmp:
        staged = Path(tmp) / dest.name
        shutil.copyfile(source, staged)
        staged.chmod(0o700 if dest.name == "sky-swarm" else 0o600)
        staged.replace(dest)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--prebuilt", action="store_true", help="use bin/sky-swarm from a verified release archive")
    args = parser.parse_args()
    home = Path.home()
    profile = Path(os.environ.get("CODEX_HOME", home / ".codex")).resolve()
    exe = home / ".local/bin/sky-swarm"
    config = profile / "config.toml"
    before = config.read_bytes() if config.exists() else b""
    servers = tomllib.loads(before.decode()).get("mcp_servers", {})
    server = servers.get("sky_swarm")
    if server is not None and (
        server.get("command") != str(exe) or server.get("args") != ["mcp"]
    ):
        raise SystemExit("sky_swarm already points to another command")
    block = f"""
[mcp_servers.sky_swarm]
command = {json.dumps(str(exe), ensure_ascii=False)}
args = ["mcp"]
startup_timeout_sec = 20.0
tool_timeout_sec = 1200.0
""".encode()
    if server is None:
        tomllib.loads((before + block).decode())
    if args.prebuilt:
        binary = ROOT / "bin/sky-swarm"
        if not binary.is_file() or binary.is_symlink() or not os.access(binary, os.X_OK):
            raise SystemExit("Missing executable bin/sky-swarm. Check the release archive.")
    else:
        subprocess.run(["cargo", "build", "--release", "--locked"], cwd=ROOT, check=True)
        binary = ROOT / "target/release/sky-swarm"
    install(binary, exe)
    for name in ("SKILL.md", "agents/openai.yaml"):
        install(ROOT / "skill/sky-swarm" / name, profile / "skills/sky-swarm" / name)
    if server is None:
        with config.open("a+b") as f:
            f.seek(0)
            if f.read() != before:
                raise SystemExit("Config changed concurrently. Run connect.py again.")
            f.write(block)
    print("Installed sky_swarm. Open a new Codex thread to load the tools.")


if __name__ == "__main__":
    os.umask(0o077)
    main()
