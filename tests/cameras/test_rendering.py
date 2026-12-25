"""A rendition difference requires a verified, independently measured renderer path."""

import unittest

import evidence
import rendering


class RenderComparison(unittest.TestCase):
    def setUp(self):
        self.raw = {
            "file": "1541.ARW",
            "report": "full.json",
            "sha256": "1" * 64,
            "full": [8, 6],
            "thumbnail": [4, 3],
            "preview": [8, 6],
            "transition": {"identityMAE": 6},
            "delivery": [
                "delivery=artifact kind=Developed origin=Some(RawSensor)",
                'full_backend=Some("AppleCoreImage") fallback=None',
            ],
            "metalRegion": [0, 0, 4, 3],
            "metalLumaEdge": 8,
            "thumbnailMAE": [1, 2, 8],
            "previewMAE": [1, 1, 3],
            "reference": "primary",
            "fullMAE": [1, 2, 6],
            "errors": ["full RGB MAE 6.00 > 3"],
            "fullSystemReference": "ColorSync sRGB",
            "systemMetalReference": "ColorSync RAW (sRGB)",
            "fullSystemMAE": [0, 0, 0],
            "systemMetalMAE": [1, 2, 3],
            "systemMetalGrid": [8, 6],
            "systemMetalBox": [0, 0, 4, 3],
            "systemMetalLumaEdge": 8,
            "systemDifferences": [],
            "systemMetalDifferences": [],
        }

    def evaluate(self, **updates):
        case = self.raw | updates
        return rendering.evaluate(case, evidence.verdict(case))

    def test_preserve_look_difference_and_reject_other_errors(self):
        row = self.evaluate()
        self.assertEqual(row["status"], "passed")
        self.assertEqual(row["renditionDifferences"], self.raw["errors"][0])
        self.assertEqual(row["originalErrors"], self.raw["errors"][0])
        for changes in (
            {"errors": self.raw["errors"] + ["full delivery: GPU pixel mismatch"]},
            {"errors": ["full RGB MAE 90.00 > 3"]},
            {"systemDifferences": ["aspect changed"]},
            {"previewMAE": [0, 0, 3.01]},
            {"thumbnailMAE": [0, 0, 8.01]},
            {"fullSystemMAE": [0, 0, 3.0000001]},
            {"systemMetalMAE": [0, 0, 3.0000001]},
            {"metalLumaEdge": 5.99},
        ):
            with self.subTest(changes=changes):
                self.assertEqual(self.evaluate(**changes)["status"], "failed")

    def test_require_the_selected_developer_and_both_comparisons(self):
        for changes in (
            {"fullSystemReference": None},
            {"delivery": self.raw["delivery"][:1]},
            {"fullSystemMAE": [0, 0, float("nan")]},
            {"systemMetalMAE": None},
            {"fullMAE": None},
            {"transition": None},
        ):
            with self.subTest(changes=changes), self.assertRaises(ValueError):
                self.evaluate(**changes)

    def test_never_substitute_a_system_measurement_for_jpeg(self):
        row = self.evaluate(
            file="a.JPG",
            delivery=["delivery=artifact kind=Original origin=Some(PrimaryImage)"],
            metalComparison="primary JPEG",
            metalMAE=[0, 0, 0],
            referenceLumaEdge=8,
        )
        self.assertEqual(row["status"], "failed")
        self.assertFalse(row["renditionDifferences"])

    def test_hsp_requires_same_region_and_mapping_without_losing_ffmpeg_findings(self):
        hsp = {
            "file": "a.HSP",
            "delivery": ["delivery=artifact kind=Decoded origin=Some(PrimaryImage)"],
            "metalComparison": "primary HSP",
            "metalMAE": [1, 1, 4],
            "referenceLumaEdge": 9,
            "orientation": 1,
            "systemSize": [8, 6],
            "systemMetalReference": "ColorSync HSP (sRGB)",
            "fullSystemReference": "HSP HEVC via ColorSync sRGB",
            "errors": ["native HSP RGB MAE 4.00 > 3", *self.raw["errors"]],
        }
        row = self.evaluate(**hsp)
        self.assertEqual(row["status"], "passed")
        self.assertIn("native HSP", row["renditionDifferences"])
        self.assertEqual(self.evaluate(**hsp, systemMetalLumaEdge=12)["status"], "failed")
        with self.assertRaises(ValueError):
            self.evaluate(**hsp, systemMetalBox=[1, 0, 5, 3])
