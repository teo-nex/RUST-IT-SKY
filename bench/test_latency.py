"""Accounting and comparison on failed or partially metered attempts."""

import unittest

from latency_score import group, total
from test_paired import call


class Latency(unittest.TestCase):
    def test_partial_usage(self):
        failed = {"role": "terra", "input": None, "cached": None, "output": None}
        sample = {"ok": False, "wall_ms": 8000, "calls": [call(), failed]}
        a = total([sample])
        self.assertEqual(
            (a["model_calls"], a["terra_calls"], a["unpriced_calls"]), (2, 1, 1)
        )
        self.assertIsNone(a["usd"])
        self.assertIsNone(a["cache_fraction_min"])
        self.assertEqual(a["priced_subtotal_usd"], a["astra_usd"])
        self.assertEqual(a["wall_ms"], 8000)

    def test_failed_calls_count_in_elapsed_but_never_win(self):
        items = []
        for variant in ["fast", "previous"]:
            for task in ["one", "two"]:
                ok = variant != "fast" or task == "one"
                ms = 2000 if variant == "fast" else 4000
                items.append(
                    {
                        "task": task,
                        "variant": variant,
                        "wall_ms": ms,
                        "ok": ok,
                        "calls": [{**call(), "ms": ms}],
                    }
                )
        result = group(items)
        self.assertEqual(result["fast"]["per_accepted_ms"], 4000)
        self.assertEqual(result["fast_vs_previous"]["fast_wins_time"], 1)
        self.assertEqual(result["fast_vs_previous"]["both_passed"], 1)
        self.assertEqual(result["fast_vs_previous"]["per_accepted_ms_saving_pct"], 0)

    def test_overlap_is_not_removed_twice(self):
        from latency_score import workload

        trial = {
            "calls": [
                {"role": "terra", "start_ms": a, "end_ms": b}
                for a, b in [(0, 13), (2, 8), (4, 6), (15, 18), (16, 19)]
            ]
        }
        value = workload([trial])
        self.assertEqual(value["terra_busy_ms"], 17)
        self.assertEqual(value["terra_interval_ms"], 27)
        self.assertEqual(value["terra_overlap_ms"], 10)
