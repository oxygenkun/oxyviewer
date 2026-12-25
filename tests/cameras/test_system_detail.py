"""Offline controls for the secondary RAW comparison and decoder coverage."""

import tempfile
import unittest
from pathlib import Path
from unittest.mock import patch

import check
import fetch
import matrix
import system_detail
from PIL import Image, ImageOps


class RawDetail(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.source = self.directory / "camera.RW2"
        self.shot = self.directory / "full-metal.png"
        self.sensor = Image.new("RGB", (51, 47))
        self.sensor.putdata([(x * 5, y * 5, x ^ y) for y in range(47) for x in range(51)])
        self.bounds = (7, 3, 48, 32)
        self.case = {
            "file": self.source.name,
            "full": [41, 29],
            "metalRegion": [7, 4, 17, 11],
            "errors": ["full RGB MAE 14 > 3"],
        }

    def compare(self):
        system_detail.compare(self.source, self.directory, self.case, self.sensor.size, self.bounds)

    def test_dimension_output_requires_both_axes_once(self):
        width = "  pixelWidth: 51\n"
        height = "  pixelHeight: 47\n"
        with patch.object(system_detail.subprocess, "check_output") as output:
            output.return_value = height + width
            self.assertEqual(system_detail.dimensions(self.source), self.sensor.size)
            for invalid in [width, width * 2, height * 2 + width, height + "pixelWidth: 0"]:
                output.return_value = invalid
                with self.subTest(output=invalid), self.assertRaises(ValueError):
                    system_detail.dimensions(self.source)

    def test_crop_before_orientation_matches_displayed_region(self):
        def convert(args, **kwargs):
            self.assertNotIn("-Z", args)
            self.assertIn("--matchTo", args)
            offset = args.index("--cropOffset")
            extent = args.index("--cropToHeightWidth")
            top, left = map(int, args[offset + 1 : offset + 3])
            h, w = map(int, args[extent + 1 : extent + 3])
            sample = self.sensor.crop((left, top, left + w, top + h))
            exif = Image.Exif()
            exif[274] = self.case["orientation"]
            sample.save(args[-1], exif=exif)

        for orientation in range(1, 9):
            with (
                self.subTest(orientation=orientation),
                patch.object(system_detail.subprocess, "run", side_effect=convert),
            ):
                frame = self.sensor.crop(self.bounds)
                frame.getexif()[274] = orientation
                expected = ImageOps.exif_transpose(frame)
                self.case.update(full=expected.size, orientation=orientation)
                expected.crop((7, 4, 24, 15)).save(self.shot)
                self.compare()
                row = matrix.record(self.case)
                self.assertEqual(row["systemMetalGrid"], "51x47")
                self.assertEqual(row["systemMetalMAEMax"], 0)
                self.assertIsNone(row["metalMAEMax"])
                self.assertEqual(row["systemMetalLumaEdge"], row["metalLumaEdge"])
                self.assertEqual(row["status"], "failed")

    def test_incompatible_grid_or_invalid_orientation_never_rescaled(self):
        Image.new("RGB", (17, 11)).save(self.shot)
        with patch.object(system_detail.subprocess, "run") as convert:
            for orientation in [0, 9, True, 1.0]:
                self.case.update(orientation=orientation)
                with self.assertRaisesRegex(ValueError, "orientation"):
                    self.compare()
            self.case.update(orientation=1, full=[82, 58])
            with self.assertRaisesRegex(ValueError, "1:1"):
                self.compare()
            convert.assert_not_called()

    def test_wrong_system_pixels_remain_a_separate_diagnostic(self):
        self.case.update(errors=[])
        Image.new("RGB", (17, 11), "white").save(self.shot)
        with patch.object(system_detail, "crop", return_value=Image.new("RGB", (17, 11))):
            self.compare()
        row = matrix.record(self.case)
        self.assertIn("native system RGB MAE", row["systemMetalDifferences"])
        self.assertEqual(row["systemMetalMAEMax"], 255)
        self.assertEqual(row["status"], "passed")

    def test_active_scope_pins_actual_delivery(self):
        self.assertEqual(set(check.ACTIVE_SOURCE.values()), {"sensor", "embedded"})
        developed = {n for n, source in check.ACTIVE_SOURCE.items() if source == "sensor"}
        self.assertCountEqual(
            developed, [fetch.filename(r).name for r in fetch.select("developed")]
        )
        sensor = "delivery=artifact kind=Developed origin=Some(RawSensor)"
        embedded = "delivery=artifact kind=Embedded origin=Some(EmbeddedPreview)"
        for name, size in check.ACTIVE.items():
            correct, wrong = (sensor, embedded) if name in developed else (embedded, sensor)
            case = {
                "file": name,
                "full": size,
                "cameraCrop": size,
                "delivery": [correct],
                "errors": [],
            }
            check.check_active(case, size)
            self.assertFalse(case["errors"])
            case.update(delivery=[wrong])
            check.check_active(case, size)
            self.assertTrue(case["errors"])
