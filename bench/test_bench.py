"""Offline regression tests. No Sky sessions, gateway access, or model calls."""

import json
import tempfile
import unittest
from pathlib import Path

import heavy
import report
import run


class Bench(unittest.TestCase):
    def test_suites(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for name, size, count in [
                ("full", 64, 4160),
                ("panel", 8, 520),
                ("extra", 4, 274),
            ]:
                d = root / name
                run.generate(name, d)
                self.assertIsNone(run.different_fixture(name, d))
                ns = json.loads((d / "counts.json").read_text())
                self.assertEqual(len(ns), size)
                self.assertEqual(sum(ns.values()), count)
                for key, n in ns.items():
                    self.assertEqual(
                        (d / "tests" / f"{key}.rs").read_text().count("assert_eq!"), 2
                    )
                    self.assertEqual(
                        (d / "holdout" / f"{key}.rs").read_text().count("assert_eq!"), n
                    )
            for f in (root / "panel").rglob("*.rs"):
                self.assertEqual(
                    f.read_bytes(),
                    (root / "full" / f.relative_to(root / "panel")).read_bytes(),
                )
            altered = root / "extra" / "holdout" / "nearest_span.rs"
            altered.write_text("")
            self.assertEqual(run.different_fixture("extra", root / "extra"), altered)

    def test_heavy_revision(self):
        with tempfile.TemporaryDirectory() as tmp:
            a, b = Path(tmp) / "original", Path(tmp) / "revised"
            heavy.generate(a)
            heavy.generate(b, revise=True)
            self.assertEqual(
                sum(json.loads((a / "counts.json").read_text()).values()), 696
            )
            self.assertEqual(
                sum(json.loads((b / "counts.json").read_text()).values()), 720
            )
            changed = {
                str(f.relative_to(a))
                for f in a.rglob("*")
                if f.is_file() and f.read_bytes() != (b / f.relative_to(a)).read_bytes()
            }
            self.assertEqual(
                changed,
                {
                    "inputs/lex.py",
                    "holdout/lex.rs",
                    "holdout/postfix.rs",
                    "holdout/evaluate.rs",
                    "counts.json",
                },
            )
            self.assertIn(
                'Some(-3); assert_eq!(crate::evaluate::evaluate("-7÷3"), expected);',
                (b / "holdout/evaluate.rs").read_text(),
            )

    def test_public_refs(self):
        stats = [{"run": "/local/study"}]
        jobs = [{"run": "live", "evidence": p} for p in
                ("/local/one/job", "/local/two/job", None)]
        calls = [{"evidence": "/local/two/job", "attempt": 1}]
        report.PublicRefs().redact(stats, jobs, calls)
        self.assertEqual(stats, [{"run": "run-0001"}])
        self.assertEqual([j["evidence"] for j in jobs], ["job-0001", "job-0002", None])
        self.assertEqual(calls, [{"evidence": "job-0002", "attempt": 1}])
        self.assertEqual(jobs[0]["run"], "live")

    def test_peak(self):
        self.assertEqual(report.concurrency([(0, 2), (2, 5), (5, 5)]), (1, 5))
        self.assertEqual(report.concurrency([(0, 6), (1, 2), (3, 5)]), (2, 3))
        self.assertEqual(report.concurrency([(n, 70) for n in range(64)]), (64, 7))

    def test_cost(self):
        usage = {
            "input_tokens": 1000,
            "cached_input_tokens": 800,
            "output_tokens": 100,
            "reasoning_tokens": 90,
        }
        self.assertEqual(report.dollars(usage), 0.00074)
        self.assertIsNone(report.dollars({**usage, "cache_write_tokens": 200}))
        self.assertIsNone(report.dollars({**usage, "cached_input_tokens": 1001}))
        self.assertIsNone(report.dollars({}))
