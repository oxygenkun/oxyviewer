"""Offline controls for the alternative LibRaw delivery check."""

import tempfile
import unittest
from pathlib import Path

import check
import fetch
import libraw_detail
import matrix
from PIL import Image


class LibrawDetail(unittest.TestCase):
    def test_pinned_grids_use_sensor_coordinates_and_decoder_margins(self):
        cases = {
            "3255.ARQ": (
                {"DefaultCropOrigin": "8 8", "DefaultCropSize": "7952 5304"},
                (8, 8, 7960, 5312),
            ),
            "1865.RAF": (
                {"RawImageCropTopLeft": "21 16", "RawImageCroppedSize": "6000 4000"},
                (16, 15, 6016, 4015),
            ),
            "4722.NEF": ({"CropArea": "8 7 4770 3180"}, (8, 7, 4778, 3187)),
        }
        self.assertCountEqual(cases, [fetch.filename(r).name for r in fetch.select("libraw")])
        for name, (tags, expected) in cases.items():
            with self.subTest(name=name):
                grid = libraw_detail.GRIDS[name]
                suffix = Path(name).suffix
                size = check.ACTIVE[name]
                self.assertEqual(check.ACTIVE_SOURCE[name], "sensor")
                valid = tags | {"Orientation": 1}
                self.assertEqual(libraw_detail.native_box(suffix, valid, grid, size), expected)
                for invalid in (tags, {"Orientation": 1}, tags | {"Orientation": 6}):
                    with self.assertRaises(ValueError):
                        libraw_detail.native_box(suffix, invalid, grid, size)
                for wrong in ((1, 1, 0, 0), (*grid[:2], 64, 64)):
                    with self.assertRaises(ValueError):
                        libraw_detail.native_box(suffix, valid, wrong, size)
                with self.assertRaises(ValueError):
                    libraw_detail.native_box(suffix, valid, grid, size[::-1])

    def test_equal_patch_preserves_failures_and_shifted_pixels_fail(self):
        # A one-pixel displacement swaps red and blue with no mean color change.
        sensor = Image.new("RGB", (98, 98))
        sensor.putdata(
            [(255, 0, 0) if x % 2 else (0, 0, 255) for _ in range(98) for x in range(98)]
        )
        bounds = 1, 1, 97, 97
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            sensor.crop(bounds).resize((32, 32), Image.Resampling.BOX).save(directory / "full.png")
            for delta in (0, 1):
                shot = sensor.crop((1 + delta, 1, 33 + delta, 33))
                shot.save(directory / "full-metal.png")
                result = {
                    "file": "demo.NEF",
                    "full": [96, 96],
                    "metalRegion": [0, 0, 32, 32],
                    "errors": ["camera mismatch"],
                    "systemMetalDifferences": ["wrong grid"],
                }
                libraw_detail.compare_pixels(directory, result, sensor, bounds)
                row = matrix.record(result)
                self.assertEqual(row["librawMetalBox"], "1 1 33 33")
                self.assertEqual(row["metalLibrawMAEMax"], 255 * delta)
                self.assertEqual(row["fullLibrawMAEMax"], 0)
                self.assertEqual(row["systemMetalDifferences"], "wrong grid")
                self.assertEqual(result["errors"][0], "camera mismatch")
                self.assertEqual(len(result["errors"]), 1 + delta)
                if delta:
                    self.assertIn("metal LibRaw RGB MAE", result["errors"][1])
