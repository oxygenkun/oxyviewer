"""Offline checks for the independent, grouped inspector metadata oracle."""

import unittest
from pathlib import Path

import capture
import check
import latency


class CaptureDetails(unittest.TestCase):
    def test_opposite_tint_conventions_and_sony_sentinels(self):
        sony = {
            "IFD0:Make": "SONY",
            "Sony:ColorCompensationFilter": -1,
            "Sony:ColorTemperature": 0,
            "Sony:SequenceNumber": 0,
            "Sony:ReleaseMode": 0,
            "Sony:DynamicRangeOptimizer": 20,
            "QuickTime:ChromaFormat": 2,
            "File:YCbCrSubSampling": "2 2",
        }
        fields = capture.extra_fields(sony, ".HIF")
        self.assertEqual(fields["chromaSubsampling"], "4:2:2")
        self.assertEqual(fields["tint"], "-1 (G)")
        self.assertEqual(fields["colorTemperature"], "Auto")
        self.assertEqual(fields["dynamicRangeOptimizer"], "Lv5")
        self.assertEqual(fields["releaseMode"], "Normal")
        self.assertIsNone(fields["sequenceNumber"])
        burst = capture.extra_fields(
            sony | {"Sony:SequenceNumber": 15, "Sony:ReleaseMode": 2}, ".ARW"
        )
        self.assertEqual(burst["sequenceNumber"], 15)
        self.assertEqual(burst["releaseMode"], "Continuous")
        self.assertNotIn("chromaSubsampling", burst)
        canon = capture.extra_fields(
            sony
            | {
                "IFD0:Make": "Canon",
                "Canon:WBShiftGM": -1,
                "Canon:AutoLightingOptimizer": 3,
            },
            ".JPG",
        )
        self.assertEqual(canon["chromaSubsampling"], "4:2:0")
        self.assertEqual(canon["tint"], "-1 (M)")
        self.assertEqual(canon["dynamicRangeOptimizer"], "Off")
        self.assertNotIn("releaseMode", canon)

    def test_exposure_precision_and_units(self):
        for actual in ("+0.33 EV", "+0.333 EV"):
            self.assertTrue(capture.matches("exposureCompensation", 1 / 3, actual))
        for actual in ("+0.34 EV", "+0.33", None, "-0.33 EV", "nan EV"):
            self.assertFalse(capture.matches("exposureCompensation", 1 / 3, actual))
        self.assertFalse(capture.matches("sequenceNumber", 1, True))

    def test_compare_checks_blank_fields_and_xmp_precedence(self):
        tags = {
            "IFD0:Make": "NIKON CORPORATION",
            "IFD0:Model": "NIKON D6",
            "ExifIFD:LensMake": "   ",
            "ExifIFD:LensModel": " VR 70-200mm f/2.8E  ",
            "XMP-aux:Lens": "70.0-200.0 mm f/2.8",
            "XMP-crs:Tint": "+24",
            "XMP-crs:ColorTemperature": 5350,
        }
        report = dict.fromkeys(check.FIELDS.values()) | {
            "cameraMake": tags["IFD0:Make"],
            "cameraModel": tags["IFD0:Model"],
            "lensMake": None,
            "lensModel": tags["XMP-aux:Lens"],
            "exposureCompensation": None,
            "colorTemperature": "5350 K",
            "tint": "24",
        }
        self.assertFalse(capture.compare(tags, "a.NEF", report)[1])
        for patch in (
            {"lensMake": ""},
            {"lensModel": "VR 70-200mm f/2.8E"},
            {"iso": "100"},
            {"tint": "+24 (M)"},
        ):
            self.assertTrue(capture.compare(tags, "a.NEF", report | patch)[1])
        del report["lensMake"]
        self.assertTrue(capture.compare(tags, "a.NEF", report)[1])

    def test_read_order_and_repeat_time_are_mandatory(self):
        paths = [Path("a.JPG"), Path("b.JPG")]
        rows = [{"path": str(p)} for p in paths]
        self.assertEqual(capture.ordered(rows, "path", paths), rows)
        for bad in (rows[:1], rows[::-1], [rows[0], rows[0]]):
            with self.assertRaises(ValueError):
                capture.ordered(bad, "path", paths)
        for attempts in (
            [{}],
            [{"metadata": 1}, {}],
            [{"metadata": 1}, {"metadata": float("nan")}],
        ):
            with self.assertRaises(ValueError):
                list(latency.summarize(capture.measurements([{"file": "a.JPG", "ms": attempts}])))
