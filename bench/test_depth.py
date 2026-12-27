"""Offline checks for the protocol and the accounting ledger."""

import json
import tempfile
import unittest
from pathlib import Path

import depth
from compare_depth import compare

ROOT = Path(__file__).resolve().parents[1] / "evidence/depth"


class Study(unittest.TestCase):
    def test_oracles(self):
        frozen = json.loads((ROOT / "oracle.json").read_text())
        for stage, edits in depth.CHANGES.items():
            patch, counts = depth.changes(stage)
            self.assertEqual(len(edits), 4)
            self.assertEqual(counts, frozen[stage])
            self.assertEqual(sum(r["tested"] for r in counts.values()), 777)
            self.assertEqual(sum(k.startswith("inputs/") for k in patch), 4)
            self.assertEqual(sum(k.startswith("holdout/") for k in patch), 12)
            self.assertTrue(all(counts[k]["changed"] for k in edits))

    def test_restore_even_on_exception(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "f").write_text("before")
            with (
                self.assertRaises(RuntimeError),
                depth.temporary_edits(root, {"f": "after"}),
            ):
                self.assertEqual((root / "f").read_text(), "after")
                raise RuntimeError
            self.assertEqual((root / "f").read_text(), "before")

    def test_balanced_combinations(self):
        rows = compare(ROOT)["balanced_sensitivity"]
        self.assertEqual(len(rows), 4)
        self.assertEqual(len({tuple(a for a, _ in r["pairs"]) for r in rows}), 4)
        for row in rows:
            self.assertEqual(
                [a.split("_")[0] for a, _ in row["pairs"]], ["first", "middle", "last"]
            )
            self.assertEqual(row["pairs"][0], ["first_a2", "first_b2"])
            self.assertAlmostEqual(
                row["savings_pct"],
                (1 - row["api_usd"] / row["full_usd"]) * 100,
                delta=0.00051,
            )

    def test_ledger(self):
        self.assertEqual(
            json.loads((ROOT / "comparison.json").read_text()), compare(ROOT)
        )


if __name__ == "__main__":
    unittest.main()
