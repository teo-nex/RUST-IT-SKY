import json
import tempfile
import unittest
from pathlib import Path

from latency_score import total
from stock import MODEL, events, pause_needed
from stock_score import concurrency, ledger_index


def fake(a, b):
    return {"start_ms": a, "end_ms": b}


class StockTests(unittest.TestCase):
    def test_full_overlap_measures_wall_time(self):
        calls = [fake(0, 100), fake(4, 50), fake(6, 20), fake(11, 17), fake(17, 20)]
        self.assertEqual(
            concurrency(calls), {"peak": 4, "parallel_ms": 46, "all_four_ms": 9}
        )

    def test_touching_is_not_parallel(self):
        self.assertEqual(concurrency([fake(4, 8), fake(0, 4)])["peak"], 1)

    def test_pricing_distinguishes_misses(self):
        c = {"role": "terra", "input": 10000, "cached": None, "output": 100}
        s = total([{"wall_ms": 99, "ok": True, "calls": [c]}])
        self.assertEqual(s["missing_cache"], 1)
        self.assertEqual(s["usd"], 0.0105)
        self.assertEqual(s["best_missing_cache_usd"], 0.001)

    def test_unpriced_failure(self):
        row = {
            "proofs": [],
            "wall_ms": 901,
            "ok": False,
            "calls": [{"role": "terra", "input": None}],
        }
        self.assertTrue(pause_needed(row))
        result = total([row])
        self.assertIsNone(result["usd"])
        self.assertEqual(result["unpriced_calls"], 1)
        self.assertEqual(result["wall_ms"], 901)

    def test_ledger_does_not_reuse_timestamp(self):
        key = {"job": "bulk", "attempt": 1, "start_ms": 43, "end_ms": 99}
        rows = [{"name": "a1", "calls": [key, key]}]
        with self.assertRaises(AssertionError):
            ledger_index(rows, {"trial": [{**key, "name": "a1", "status": None}]})

    def test_open_request_is_incomplete(self):
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "events.jsonl"
            p.write_text(
                json.dumps({"event": "model_request", "ts_ms": 0, "model": MODEL})
                + "\n"
            )
            with self.assertRaises(AssertionError):
                events(p, "test")
