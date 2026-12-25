"""Regression tests for native camera comparisons of Metal readbacks."""

import shutil
import tempfile
import unittest
from pathlib import Path
from unittest import mock

import check
import fetch
import heif_sdr
import matrix
import native_detail
from PIL import Image, ImageOps


class NativeDetail(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.path = self.directory / "camera.JPG"
        self.shot = self.directory / "full-metal.png"
        self.image = Image.new("RGB", (41, 29))
        self.image.putdata([(x * 6, y * 8, x ^ y) for y in range(29) for x in range(41)])
        self.image.save(self.path)
        self.case = {
            "file": self.path.name,
            "metalRegion": [7, 4, 17, 11],
            "full": [41, 29],
            "errors": [],
        }

    def compare(self, paired=False):
        native_detail.compare(self.case, self.directory, self.path, paired)

    def test_off_center_crop_matches_full_rotation_and_reflection(self):
        for orientation in range(1, 9):
            with self.subTest(orientation=orientation):
                exif = Image.Exif()
                exif[274] = orientation
                self.image.save(self.path, exif=exif)
                with Image.open(self.path) as image:
                    frame = ImageOps.exif_transpose(image)
                patch = native_detail.jpeg_patch(self.path, frame.size, self.case["metalRegion"])
                self.assertEqual(patch, frame.crop((7, 4, 24, 15)))

    def test_embedded_source_crop_uses_parent_rotation_once(self):
        path = Path("camera.CR3")
        tags = {
            "Orientation": 8,
            "PreviewImage": "(Binary data 125 bytes)",
            "JpgFromRaw": "(Binary data 875 bytes)",
            "ImageWidth": 41,
            "ImageHeight": 29,
            "CroppedImageLeft": 3,
            "CroppedImageTop": 2,
            "CroppedImageWidth": 27,
            "CroppedImageHeight": 25,
        }
        with mock.patch.object(
            check.subprocess, "check_output", return_value=self.path.read_bytes()
        ) as extract:
            embedded = check.embedded_jpeg(path, tags)
            kind, size, _ = check.reference(path, tags, embedded=embedded)
        extract.assert_called_once_with(["exiftool", "-b", "-JpgFromRaw", path], timeout=30)
        self.assertEqual((kind, size), ("JpgFromRaw (camera crop)", (25, 27)))
        self.case.update(
            reference=kind,
            referenceSize=size,
            full=list(size),
            delivery=["delivery=artifact kind=Embedded origin=Some(EmbeddedPreview)"],
        )
        with Image.open(self.path) as image:
            frame = image.crop((3, 2, 30, 27)).transpose(Image.Transpose.ROTATE_90)
            frame.crop((7, 4, 24, 15)).save(self.shot)
        native_detail.compare(self.case, self.directory, path, False, embedded=embedded)
        check.check_embedded(self.case, (kind, size))
        self.assertEqual(self.case["errors"], [])
        self.assertEqual(self.case["metalMAE"], [0, 0, 0])
        Image.new("RGB", (17, 11), "white").save(self.shot)
        native_detail.compare(self.case, self.directory, path, False, embedded=embedded)
        self.assertIn("native embedded JPEG RGB MAE", self.case["errors"][0])

    def test_embedded_reference_requires_identical_size_and_delivery(self):
        data = self.path.read_bytes()
        embedded = native_detail.EmbeddedJPEG("PreviewImage", data, None, 1)
        self.assertIsNone(embedded.patch([82, 58], self.case["metalRegion"]))
        with self.assertRaisesRegex(ValueError, "Invalid camera JPEG crop"):
            native_detail.EmbeddedJPEG("PreviewImage", data, (0, 0, 42, 29), 1).patch(
                [42, 29], self.case["metalRegion"]
            )
        expected = ("PreviewImage", (41, 29))
        self.case.update(reference=expected[0], referenceSize=expected[1])
        check.check_embedded(self.case, expected)
        self.assertIn("missing native embedded", self.case["errors"][0])
        self.case.update(metalComparison="embedded JPEG", reference="JpgFromRaw", errors=[])
        check.check_embedded(self.case, expected)
        self.assertIn("expected camera reference", self.case["errors"][0])

    def test_embedded_scope_only_pins_raws_with_a_camera_reference(self):
        files = [fetch.filename(row).name for row in fetch.select("embedded")]
        self.assertCountEqual(files, check.EMBEDDED.keys())
        self.assertFalse(set(files).intersection(fetch.PAIRS))
        for name, (tag, size) in check.EMBEDDED.items():
            self.assertNotIn(Path(name).suffix.upper(), fetch.NONRAW)
            self.assertGreater(min(size), 0)
            self.assertIn(
                tag.split()[0],
                {"JpgFromRaw", "JpgFromRaw2", "PreviewImage", "SubIFD1:PreviewImage"},
            )
            if name in check.ACTIVE:
                self.assertEqual(size, check.ACTIVE[name])

    def test_camera_multi_picture_jpeg_uses_primary_frame(self):
        self.image.save(
            self.path, format="MPO", save_all=True, append_images=[ImageOps.invert(self.image)]
        )
        with Image.open(self.path) as image:
            self.assertEqual(image.format, "MPO")
            image.crop((7, 4, 24, 15)).save(self.shot)
        self.compare()
        row = matrix.record(self.case)
        self.assertEqual(row["metalMAEMax"], 0)
        self.assertEqual(row["metalRegion"], "7 4 17 11")
        self.assertGreater(row["metalLumaEdge"], 0)
        self.assertEqual(row["metalLumaEdge"], row["referenceLumaEdge"])

    def test_blurred_or_wrong_pixels_fail_primary_and_are_reported_for_pairs(self):
        Image.new("RGB", (17, 11), "white").save(self.shot)
        self.compare(paired=True)
        self.assertEqual(self.case["errors"], [])
        self.assertGreater(max(self.case["metalMAE"]), 3)
        self.assertEqual(self.case["metalLumaEdge"], 0)
        self.compare()
        self.assertIn("native JPEG RGB MAE", self.case["errors"][0])

    def test_no_scaling_to_force_a_match(self):
        Image.new("RGB", (17, 11)).save(self.shot)
        self.case["full"] = [82, 58]
        self.compare(paired=True)
        self.assertEqual(self.case["metalComparison"], "different companion dimensions")
        self.assertNotIn("metalMAE", self.case)
        with self.assertRaisesRegex(ValueError, "JPEG display size"):
            self.compare()

    def test_smaller_companion_allows_an_exact_embedded_reference(self):
        embedded = native_detail.EmbeddedJPEG("JpgFromRaw", self.path.read_bytes(), None, 1)
        with Image.open(self.path) as image:
            image.crop((7, 4, 24, 15)).save(self.shot)
        self.image.resize((20, 14)).save(self.path)
        native_detail.compare(self.case, self.directory, self.path, True, embedded=embedded)
        self.assertTrue(self.case["companionDimensionsDiffer"])
        self.assertEqual(self.case["metalComparison"], "embedded JPEG")
        self.assertEqual(self.case["metalMAE"], [0, 0, 0])

    def test_companion_pass_does_not_hide_an_incorrect_embedded_delivery(self):
        with Image.open(self.path) as image:
            image.crop((7, 4, 24, 15)).save(self.shot)
        self.compare(paired=True)
        companion = self.case["metalMAE"]
        self.assertEqual(companion, [0, 0, 0])
        raw = self.path.with_suffix(".ARW")
        Image.new("RGB", self.image.size, "white").save(self.path)
        wrong = native_detail.EmbeddedJPEG("JpgFromRaw", self.path.read_bytes(), None, 1)
        native_detail.compare_paired_source(self.case, self.directory, raw, {}, wrong)
        row = matrix.record(self.case)
        self.assertEqual(row["metalComparison"], "paired JPEG")
        self.assertEqual(row["metalMAEMax"], 0)
        self.assertEqual(row["sourceMetalComparison"], "embedded JPEG")
        self.assertGreater(row["sourceMetalMAEMax"], 3)
        self.assertIn("native embedded JPEG RGB MAE", row["errors"])
        with self.assertRaisesRegex(ValueError, "same-size"):
            native_detail.compare_paired_source(self.case, self.directory, raw, {}, None)

    def test_low_contrast_blur_can_pass_rgb_but_fail_native_detail(self):
        sample = Image.new("RGB", (17, 11))
        sample.putdata([(126 + 4 * (i % 2),) * 3 for i in range(17 * 11)])
        Image.new("RGB", (17, 11), (128,) * 3).save(self.shot)
        with mock.patch.object(native_detail, "jpeg_patch", return_value=sample):
            self.compare(paired=True)
            self.assertEqual(self.case["errors"], [])
            self.compare()
        self.assertEqual(self.case["metalMAE"], [2, 2, 2])
        self.assertIn("luma detail", self.case["errors"][0])
        self.case.update(errors=[])
        with mock.patch.object(native_detail.canon_pq, "native_patch", return_value=sample):
            native_detail.compare(self.case, self.directory, Path("grid.CR3"), False, {"HDR-PQ": 1})
        self.assertIn("luma detail", self.case["errors"][0])
        self.case.update(errors=[])
        sample.paste((128,) * 3, (0, 0, 17, 11))
        sample.putpixel((1, 1), (129,) * 3)
        with mock.patch.object(native_detail, "jpeg_patch", return_value=sample):
            self.compare()
        self.assertEqual(self.case["errors"], [])

    def test_invalid_or_unavailable_region(self):
        for region in [
            None,
            (7, 4, 17, 11),
            [True, 0, 1, 1],
            [0, -1, 1, 1],
            [0, 0, 0, 1],
            [25, 4, 17, 11],
        ]:
            self.case["metalRegion"] = region
            with self.subTest(region=region), self.assertRaisesRegex(ValueError, "region"):
                self.compare()
        Image.new("RGB", (11, 17)).save(self.shot)
        self.case["metalRegion"] = [7, 4, 17, 11]
        with self.assertRaisesRegex(ValueError, "readback dimensions"):
            self.compare()

    def test_hdr_patch_uses_color_managed_png_orientation_once(self):
        def convert(args, **kwargs):
            self.assertIn("--matchTo", args)
            self.assertNotIn("-Z", args)
            exif = Image.Exif()
            exif[274] = 8
            self.image.save(args[-1], exif=exif)

        self.case["full"] = [29, 41]
        frame = self.image.transpose(Image.Transpose.ROTATE_90)
        frame.crop((7, 4, 24, 15)).save(self.shot)
        for transfer in (16, 18):
            tags = {"TransferCharacteristics": transfer, "Rotation": 1, "Orientation": 8}
            with mock.patch.object(native_detail.subprocess, "run", side_effect=convert):
                native_detail.compare(self.case, self.directory, Path("test.HIF"), True, tags)
            self.assertEqual(self.case["metalMAE"], [0, 0, 0])
            self.assertEqual(self.case["metalComparison"], "paired HEIF")

    def test_tiff_reference_does_not_apply_orientation_twice(self):
        source = self.directory / "test.tiff"
        for value in range(1, 9):
            with self.subTest(orientation=value):
                exif = Image.Exif()
                exif[274] = value
                self.image.save(source, exif=exif, compression="tiff_lzw")
                original = self.image.copy()
                original.getexif()[274] = value
                expected = ImageOps.exif_transpose(original)
                _, size, raster = check.reference(source, {"Orientation": value})
                self.assertEqual(size, expected.size)
                scaled = expected.resize((32, 32), Image.Resampling.BOX)
                self.assertEqual(raster.tobytes(), scaled.tobytes())

    def test_native_tiff_uses_its_own_orientation(self):
        source = self.directory / "test.TIF"
        tags = Image.Exif()
        tags[274] = 6
        self.image.save(source, exif=tags)
        self.case["full"] = [29, 41]
        self.image.transpose(Image.Transpose.ROTATE_270).crop((7, 4, 24, 15)).save(self.shot)
        native_detail.compare(self.case, self.directory, source, False)
        self.assertEqual(self.case["metalMAE"], [0, 0, 0])

    @unittest.skipUnless(shutil.which("ffmpeg"), "requires FFmpeg")
    def test_ffmpeg_crop_uses_display_coordinates_after_all_quarter_turns(self):
        image = self.directory / "frame.png"
        self.image.save(image)
        for steps in range(4):
            with self.subTest(steps=steps):
                _, size, actual = heif_sdr.render(
                    image, self.image.size, "[0:0]", "full", steps, self.case["metalRegion"]
                )
                frame = self.image.rotate(steps * 90, expand=True)
                self.assertEqual(size, frame.size)
                self.assertEqual(actual, frame.crop((7, 4, 24, 15)))

    def test_heif_invalid_patch_cannot_reach_ffmpeg(self):
        with mock.patch.object(heif_sdr.subprocess, "check_output") as run:
            for region in ([20, 12, 10, 10], [False, 0, 2, 1], [1, 2, 4, "9"]):
                with self.assertRaises(ValueError):
                    heif_sdr.render(self.path, (41, 29), "[0:0]", "full", 1, region)
            run.assert_not_called()


class DcfColor(unittest.TestCase):
    def test_real_dcf_hint_requires_option_file_and_yields_to_local_icc(self):
        # Use an identity sentinel so this test doesn't need macOS profiles.
        for space, index, parent, use_adobe in (
            (65535, "R03", False, True),
            (65535, "R98", False, False),
            (65535, None, False, False),
            (1, "R03", True, False),
            (2, None, False, True),
            (None, None, True, True),
        ):
            with self.subTest(space=space, index=index, parent=parent):
                image = Image.new("RGB", (4, 4))
                image.format = "JPEG"
                exif = Image.Exif()
                if space is not None:
                    exif[0x8769] = {0xA001: space}
                    if index:
                        exif[0x8769][0xA005] = {1: index}
                image.info["exif"] = exif.tobytes()
                with mock.patch("native_detail.ImageCms.profileToProfile") as convert:
                    native_detail.to_srgb(image, image, parent)
                    self.assertEqual(convert.called, use_adobe)
                    if use_adobe:
                        self.assertTrue(convert.call_args.args[1].endswith("AdobeRGB1998.icc"))
                    image.info["icc_profile"] = b"real ICC"
                    native_detail.to_srgb(image, image, parent)
                    self.assertEqual(convert.call_args.args[1].read(), b"real ICC")

    def test_hlg_signal_keeps_its_container_color(self):
        image = Image.new("RGB", (4, 4))
        image.format = "HEIF"
        exif = Image.Exif()
        exif[0x8769] = {0xA001: 65535, 0xA005: {1: "R03"}}
        image.info["exif"] = exif.tobytes()
        with mock.patch("native_detail.ImageCms.profileToProfile") as convert:
            self.assertEqual(native_detail.to_srgb(image, image), image)
            convert.assert_not_called()
