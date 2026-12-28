"""Fresh three-way comparison on the frozen paired panel. No model without --live."""

import argparse
import os
import shutil
import time
from pathlib import Path

from client import Client
from paired import attempt, digest, prepare, read, save, tree_hash
from paired_check import toolchain

DATA = Path(__file__).resolve().parents[1] / "research"
PANEL = read(DATA / "paired/panel.json")
ORDERS = ("SPF", "FPS", "PFS", "SFP", "PSF", "FSP")
NAMES = {"P": "previous", "F": "fast", "S": "solo"}


def schedule():
    for i, spec in enumerate(PANEL):
        for key in ORDERS[i % len(ORDERS)]:
            yield spec, NAMES[key]


def location(base, spec, variant):
    return base / variant / spec["name"] / ("solo" if variant == "solo" else "swarm")


class Mode:
    def __init__(self, client, fast):
        self.client = client
        self.fast = fast
        schema = client.schemas["swarm_run"]["inputSchema"]["properties"]
        if ("parallel" in schema["deps"]["enum"]) != fast or (
            "python" in schema
        ) != fast:
            raise ValueError("unexpected installed MCP executable")

    def call(self, tool, **args):
        assert tool == "swarm_run"
        args.update(jobs=min(3, args["jobs"]), pack=1)
        if self.fast:
            args.update(deps="parallel", python="auto")
        return self.client.call(tool, **args)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("base", type=Path)
    parser.add_argument("old", type=Path)
    parser.add_argument("new", type=Path)
    parser.add_argument("--live", action="store_true")
    parser.add_argument(
        "--spacing",
        type=int,
        default=0,
        help="Idle seconds between independent Terra runs outside measured calls",
    )
    args = parser.parse_args()
    base = args.base.resolve()
    tc = toolchain()
    bins = {
        k: digest(x.read_bytes())
        for k, x in [("previous", args.old), ("fast", args.new)]
    }
    if bins["previous"] == bins["fast"]:
        raise ValueError("two different builds required")
    with Client(args.old) as previous, Client(args.new) as candidate:
        tools = {
            "previous": Mode(previous, False),
            "fast": Mode(candidate, True),
            "solo": None,
        }
        if not base.exists():
            prepare(base, previous)
            if read(base / "panel.json") != PANEL:
                raise ValueError("fixture mismatch")
            for spec, variant in schedule():
                root = location(base, spec, variant).parent
                shutil.copytree(base / spec["name"] / "port", root / "port")
            save(base / "bins.json", bins)
        if bins != read(base / "bins.json") or read(base / "panel.json") != PANEL:
            raise ValueError("changed executable or task set")
        resume_at = 0
        for spec, variant in schedule():
            path = location(base, spec, variant)
            if tree_hash(path.parent / "port") != spec["fixture"]:
                raise ValueError("unapproved fixture")
            tool_path = path / "tool.json"
            if not args.live or (path / "result.json").exists():
                if tool_path.exists() and read(tool_path)["summary"]["new_delegations"]:
                    resume_at = tool_path.stat().st_mtime + args.spacing
                continue
            if (
                variant != "solo"
                and spec["budget"]
                and (delay := resume_at - time.time()) > 0
            ):
                print("spacing", round(delay, 1), flush=True)
                time.sleep(delay)
            # Existing partial directories cause attempt() to fail closed, never retry.
            print("starting", spec["name"], variant, flush=True)
            row = attempt(base / variant, spec, path.name, tools[variant], tc)
            if row["stage"] == "parent" or row.get("error") == "test_build":
                raise SystemExit("inspect missing response or exam")
            if variant != "solo":
                raw = read(path / "tool.json")
                rep = read(Path(raw["report"]))
                s = rep["summary"]
                print(
                    "jobs",
                    s["new_delegations"],
                    "peak",
                    s["meter"]["peak_in_flight_sky_requests"],
                    "calls",
                    s["meter"]["attempts"],
                    flush=True,
                )
                if s["new_delegations"]:
                    resume_at = time.time() + args.spacing
                if (
                    s.get("provider_pause")
                    or s["meter"]["coverage_gaps"]
                    or any(
                        "RATE_LIMITED" in str(r.get("error"))
                        or "PROVIDER_ERROR" in str(r.get("error"))
                        for r in rep["batches"].values()
                    )
                ):
                    raise SystemExit("inspect provider and counters before continuing")


if __name__ == "__main__":
    os.umask(0o077)
    main()
