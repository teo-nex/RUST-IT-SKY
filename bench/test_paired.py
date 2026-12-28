"""Accounting and design invariants. All tests run offline."""

import unittest
from pathlib import Path

from paired import read
from paired_agent import request
from paired_score import (
    compare,
    dollars,
    exclusive_wait,
    fee,
    latency_sensitivity,
    total,
)


def call(role="astra", cached=500):
    return {
        "role": role,
        "input": 1000,
        "cached": cached,
        "output": 100,
        "reasoning": 50,
    }


def trial(ok, ms, *calls):
    return {"ok": ok, "wall_ms": ms, "calls": list(calls)}


class Accounting(unittest.TestCase):
    def test_parallel_slow_calls(self):
        def span(a, b):
            return {**call(), "start_ms": a, "end_ms": b, "ms": b - a}

        calls = [span(0, 100), span(50, 150), span(20, 40), span(25, 45)]
        self.assertEqual(exclusive_wait(calls, 100), 125)
        quick = trial(True, 20, span(0, 20))
        pairs = [
            {"spec": {"name": "keep"}, "solo": quick, "swarm": quick},
            {
                "spec": {"name": "drop"},
                "solo": trial(True, 160, *calls),
                "swarm": quick,
            },
        ]
        data = latency_sensitivity(pairs, 100)
        self.assertEqual(data["retained_tasks"], ["keep"])
        self.assertEqual(data["measured_retained_pairs"]["swarm"]["wall_ms"], 20)
        self.assertEqual(data["adjusted_full_panel"]["solo"]["estimated_wall_ms"], 55)
        self.assertEqual(data["adjusted_full_panel"]["swarm"]["estimated_wall_ms"], 40)

    def test_api_price(self):
        # Cached input is a subset, reasoning is already part of output.
        self.assertEqual(dollars(fee(call())), 0.0082)
        self.assertEqual(dollars(fee(call("terra"))), 0.001025)
        self.assertEqual(dollars(fee(call(), "zero")), 0.012)

    def test_bad_coverage(self):
        for bad in [
            {"input": None},
            {"output": None},
            {"cached": 1001},
            {"cache_write": 1},
            {"input": 272001},
            {"output": -1},
        ]:
            with self.subTest(bad=bad), self.assertRaises(ValueError):
                fee({**call(), **bad})

    def test_missing_discount(self):
        data = total([trial(True, 23, call(cached=None))])
        self.assertEqual(data["usd"], 0.012)
        self.assertEqual(data["best_missing_cache_usd"], 0.0044)
        self.assertEqual(data["missing_cache"], 1)

    def test_failed_calls_count(self):
        a = trial(True, 1000, call())
        b = trial(False, 500, call("terra"), call("terra"))
        data = compare([{"solo": a, "swarm": b}, {"solo": a, "swarm": a}])
        self.assertEqual(data["swarm"]["per_accepted_usd"], 0.01025)
        self.assertEqual(data["swarm"]["per_accepted_ms"], 1500)
        self.assertEqual(data["per_accepted_usd_saving_pct"], -25)
        self.assertEqual(data["per_accepted_ms_saving_pct"], -50)
        self.assertIsNone(total([b])["per_accepted_ms"])
        self.assertIsNone(total([b])["per_accepted_usd"])

    def test_order_and_inventory(self):
        items = read(Path(__file__).resolve().parents[1] / "research/paired/panel.json")
        self.assertEqual(len(items), 10)
        self.assertEqual(sum(m["modules"] for m in items), 72)
        self.assertEqual(sum(m["budget"] for m in items), 32)
        self.assertEqual(sum(m["checks"] for m in items), 82100)
        for i, m in enumerate(items):
            self.assertEqual(
                m["order"], ["swarm", "solo"] if i % 2 else ["solo", "swarm"]
            )
            self.assertEqual(m["modules"], m["budget"] + m["native_count"])

    def test_source_transfer(self):
        jobs = [
            {
                "id": "f",
                "api": "fn f(x:i32) -> i32",
                "deps": [],
                "source": "SOURCE_SENTINEL",
            }
        ]
        a = request(jobs, "solo", 1)
        b = request(jobs, "swarm", 1)
        self.assertIn("SOURCE_SENTINEL", a["input"])
        self.assertNotIn("SOURCE_SENTINEL", b["input"])
        for field in ("model", "reasoning", "max_output_tokens", "instructions"):
            self.assertEqual(a[field], b[field])
