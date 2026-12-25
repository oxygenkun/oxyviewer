"""Offline coverage for native camera archives, HDR rotation and SDR range."""

import gzip
import plistlib
import tempfile
import unittest
import zipfile
from pathlib import Path
from unittest import mock

import check
import fetch
import heif_sdr
import window
from PIL import Image


class WindowPreflight(unittest.TestCase):
    def test_only_confirmed_foreground_lock_prevents_a_run(self):
        with (
            mock.patch.object(window.sys, "platform", "darwin"),
            mock.patch.object(window.subprocess, "check_output") as read,
        ):
            for console, locked in [(True, True), (False, True), (True, False)]:
                read.return_value = plistlib.dumps(
                    {
                        "IOConsoleUsers": [
                            {"kCGSSessionOnConsoleKey": console, "CGSSessionScreenIsLocked": locked}
                        ]
                    }
                )
                self.assertEqual(window.display_locked(), console and locked)
            read.return_value = b"missing"
            self.assertFalse(window.display_locked())
            read.side_effect = OSError
            self.assertFalse(window.display_locked())


class Archives(unittest.TestCase):
    def test_zip_nested_member_never_uses_an_archive_path_for_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample"
            with zipfile.ZipFile(path, "w") as archive:
                archive.writestr("Z6M3 sample/DSC_0040.HIF", b"original")
                archive.writestr("__MACOSX/._DSC_0040.HIF", b"junk")
            output = fetch.extract_sample(path, ".zip", "DSC_0040.HIF")
            self.assertEqual(output, path.with_name("unpacked"))
            self.assertEqual(output.read_bytes(), b"original")
            with zipfile.ZipFile(path, "a") as archive:
                archive.writestr("copy/DSC_0040.HIF", b"ambiguous")
            with self.assertRaises(ValueError):
                fetch.extract_sample(path, ".zip", "DSC_0040.HIF")

    def test_gzip_output_is_bounded_even_for_concatenated_members(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(fetch, "MAX_MEMBER", 8):
            path = Path(tmp) / "sample"
            path.write_bytes(gzip.compress(b"original"))
            self.assertEqual(
                fetch.extract_sample(path, ".gz", "photo.hif").read_bytes(), b"original"
            )
            path.with_name("unpacked").unlink()
            path.write_bytes(path.read_bytes() + gzip.compress(b"x"))
            with self.assertRaises(ValueError):
                fetch.extract_sample(path, ".gz", "photo.hif")


class NativeFrames(unittest.TestCase):
    def test_pq_heif_uses_png_orientation_once(self):
        def export(args, **kwargs):
            png = Image.new("RGB", (64, 32), "black")
            png.paste("red", (0, 0, 32, 32))
            tags = Image.Exif()
            tags[274] = 8
            png.save(args[-1], exif=tags)

        with mock.patch.object(check.subprocess, "run", side_effect=export):
            _, size, pixels = check.reference(
                Path("portrait.HIF"),
                {"TransferCharacteristics": 16, "Rotation": 1, "Orientation": 8},
            )
        self.assertEqual(size, (32, 64))
        self.assertEqual(pixels.getpixel((15, 0)), (0, 0, 0))
        self.assertEqual(pixels.getpixel((15, 31)), (255, 0, 0))

    def test_gh5s_full_raster_keeps_the_top_left_origin(self):
        tags = {"Model": "DC-GH5S", "SensorWidth": 4104, "SensorHeight": 2272}
        for k, v in zip(("Left", "Top", "Right", "Bottom"), (12, 8, 4028, 2264)):
            tags[f"Sensor{k}Border"] = tags[f"Crop{k}"] = v
        self.assertEqual(check.frame_bounds(".RW2", tags, (4020, 2258)), (0, 0, 4016, 2256))
        self.assertIsNone(check.frame_bounds(".RW2", tags, (4016, 2256)))
        self.assertIsNone(check.frame_bounds(".RW2", tags, (4021, 2258)))
        self.assertIsNone(check.frame_bounds(".RW2", {**tags, "SensorWidth": 4105}, (4020, 2258)))

    def test_g9_partial_sensor_margin_is_not_a_centered_crop(self):
        tags = {"Model": "DC-G9", "SensorWidth": 5264, "SensorHeight": 3912}
        for key, value in zip(("Left", "Top", "Right", "Bottom"), (18, 12, 5202, 3900)):
            tags[f"Sensor{key}Border"] = tags[f"Crop{key}"] = value
        self.assertEqual(check.frame_bounds(".RW2", tags, (5202, 3900)), (0, 0, 5184, 3888))
        self.assertEqual(check.frame_bounds(".RW2", tags, (5264, 3912)), (18, 12, 5202, 3900))
        self.assertIsNone(check.frame_bounds(".RW2", tags, (5184, 3888)))
        self.assertIsNone(check.frame_bounds(".RW2", tags, (5201, 3900)))
        self.assertIsNone(check.frame_bounds(".RW2", {**tags, "Model": "unknown"}, (5202, 3900)))

    def test_single_hevc_primary_requires_explicit_and_unique_range(self):
        tags = {
            **heif_sdr.COLOR,
            "Model": "DC-S1RM2",
            "Make": "Panasonic",
            "ColorSpace": 1,
            "CompatibleBrands": ["mif1", "heix"],
            "PanasonicImageWidth": 8144,
            "PanasonicImageHeight": 5424,
        }
        signal = """video_full_range_flag 1 = 1
colour_primaries 00000001 = 1
transfer_characteristics 00001101 = 13
matrix_coefficients 00000101 = 5"""
        stream = {
            "index": 0,
            "codec_name": "hevc",
            "width": 8144,
            "height": 5424,
            "pix_fmt": "yuv420p10le",
            "color_range": "tv",
        }
        probe = {"streams": [stream], "stream_groups": []}
        with mock.patch.object(heif_sdr.subprocess, "run", return_value=mock.Mock(stderr=signal)):
            self.assertEqual(heif_sdr.lumix_primary(Path("test.HIF"), tags, probe), (8144, 5424))
            for bad in [
                {"streams": [stream, stream]},
                {"stream_groups": [{}]},
                {"streams": [{**stream, "color_range": "pc"}]},
                {"streams": [{**stream, "width": 8143}]},
            ]:
                with self.assertRaises(ValueError):
                    heif_sdr.lumix_primary(Path("test.HIF"), tags, {**probe, **bad})
        self.assertFalse(heif_sdr.lumix({**tags, "TransferCharacteristics": 18}))
        for bad in ("", signal.replace("1 = 1\n", "0 = 0\n"), signal + "\n" + signal):
            with self.assertRaises(ValueError):
                heif_sdr.verify_vui(bad)
