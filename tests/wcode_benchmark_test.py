"""Storage integrity and comparison-contract tests for the capability runner."""
import copy
import json
from pathlib import Path
import tempfile
import unittest

import wcode_benchmark as benchmark


class ReportStorageTests(unittest.TestCase):
    def test_small_report_roundtrip_and_no_overwrite(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "report.json"
            report = {"contract": "test", "passed": False}
            benchmark.write_report(path, report)
            self.assertEqual(benchmark.load_report(path), report)
            with self.assertRaises(FileExistsError):
                benchmark.write_report(path, {"changed": True})
            self.assertEqual(benchmark.load_report(path), report)

    def test_large_unicode_report_roundtrip_and_tamper_detection(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "report.json"
            report = {"contract": "test", "payload": "é" * (benchmark.INLINE_BYTES // 2 + 37)}
            benchmark.write_report(path, report)
            manifest = json.loads(path.read_bytes())
            self.assertEqual(manifest["storage_format"], benchmark.STORAGE_FORMAT)
            self.assertGreater(len(manifest["chunks"]), 1)
            for chunk in manifest["chunks"]:
                data = (path.parent / chunk["path"]).read_bytes()
                self.assertLessEqual(len(data), benchmark.CHUNK_BYTES)
                data.decode("utf-8")
            self.assertEqual(benchmark.load_report(path), report)
            target = path.parent / manifest["chunks"][0]["path"]
            target.write_bytes(b"x" + target.read_bytes()[1:])
            with self.assertRaisesRegex(ValueError, "incomplete or changed"):
                benchmark.load_report(path)

    def test_manifest_cannot_follow_parent_escape(self):
        with tempfile.TemporaryDirectory() as directory:
            path = Path(directory) / "report.json"
            path.write_text(json.dumps({
                "storage_format": benchmark.STORAGE_FORMAT,
                "chunks": [{"path": "../other.json"}],
            }))
            with self.assertRaisesRegex(ValueError, "sibling filename"):
                benchmark.load_report(path)

    def test_different_evaluator_cannot_be_compared(self):
        report = {
            "contract": "test", "metadata": {"evaluator_sha256": "before",
                                            "source_stable_during_run": True},
            "dimensions": [], "cases": [],
        }
        after = copy.deepcopy(report)
        after["metadata"]["evaluator_sha256"] = "after"
        result = benchmark.compare(report, after)
        self.assertEqual(result["status"], "incomparable")
        self.assertIn("evaluator_sha256", result["mismatches"])


if __name__ == "__main__":
    unittest.main()
