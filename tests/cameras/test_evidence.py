"""A companion, a stale report or a wrong grid cannot pass the native reference audit."""

import json
import tempfile
import unittest
from pathlib import Path

import evidence


class NativeEvidence(unittest.TestCase):
    def setUp(self):
        self.case = {
            "file": "a.CR3",
            "report": "a.json",
            "sha256": "a" * 64,
            "errors": ["camera mismatch"],
            "metalRegion": [0, 0, 4, 3],
            "full": [8, 6],
            "metalComparison": "paired JPEG",
            "metalMAE": [0, 0, 0],
            "metalLumaEdge": 8,
            "delivery": ["delivery=artifact kind=Embedded origin=Some(EmbeddedPreview)"],
        }

    def test_require_source_even_when_the_paired_file_matches(self):
        with self.assertRaises(ValueError):
            evidence.verdict(self.case)
        case = self.case | {
            "sourceMetalComparison": "embedded JPEG",
            "sourceMetalMAE": [1, 1, 2],
            "sourceLumaEdge": 9,
        }
        row = evidence.verdict(case)
        self.assertEqual(row["patchStatus"], "passed")
        self.assertEqual(row["cameraErrors"], "camera mismatch")
        for changes in [{"sourceMetalMAE": [3.0000001, 0, 0]}, {"sourceLumaEdge": 11}]:
            self.assertEqual(evidence.verdict(case | changes)["patchStatus"], "failed")
        for changes in [
            {"sourceMetalMAE": [float("nan"), 0, 0]},
            {"metalRegion": [0, 0, 9, 1]},
            {"file": "AJKC0638.CR3"},
        ]:
            with self.assertRaises(ValueError):
                evidence.verdict(case | changes)

    def test_sensor_and_hsp_use_different_sources(self):
        sensor = self.case | {
            "delivery": ["delivery=artifact kind=Developed origin=Some(RawSensor)"],
            "systemMetalReference": "ColorSync RAW (sRGB)",
            "systemMetalMAE": [0, 1, 2],
            "systemMetalBox": [2, 0, 6, 3],
            "systemMetalGrid": [10, 6],
            "systemMetalLumaEdge": 8,
        }
        self.assertEqual(evidence.verdict(sensor)["maxChannelMAE"], 2)
        self.assertEqual(evidence.verdict(sensor | {"metalLumaEdge": 5})["patchStatus"], "failed")
        for box in ([2, 0, 6, 2], [3, 0, 7, 3], [2, 1, 6, 4]):
            with self.assertRaisesRegex(ValueError, "system crop"):
                evidence.verdict(sensor | {"systemMetalBox": box})
        with self.assertRaises(ValueError):
            evidence.verdict(sensor | {"file": "4722.NEF"})
        hsp = sensor | {
            "file": "a.HSP",
            "delivery": [],
            "metalComparison": "primary HSP",
            "metalMAE": [1, 2, 4],
            "referenceLumaEdge": 9,
        }
        self.assertEqual(evidence.verdict(hsp)["patchStatus"], "failed")
        with self.assertRaises(ValueError):
            evidence.verdict(hsp | {"metalComparison": "primary HEIF"})

    def test_rejects_mixed_builds_before_combining_cases(self):
        with tempfile.TemporaryDirectory() as tmp:
            reports = [Path(tmp) / name for name in ("a", "b")]
            for path in reports:
                path.write_text(json.dumps({"binarySha256": path.name * 64}))
            with self.assertRaisesRegex(ValueError, "one build"):
                evidence.audit(reports)
