"""Offline checks for the HSP ColorSync diagnostic. No camera files or tools required."""

import json
import tempfile
import unittest
from pathlib import Path
from struct import pack
from unittest.mock import patch

import check
import hsp
import matrix
from PIL import Image

SIGNAL = {
    "codec_name": "hevc",
    "profile": "Main 10",
    "width": 6000,
    "height": 4000,
    "coded_width": 6000,
    "coded_height": 4000,
    "sample_aspect_ratio": "1:1",
    "pix_fmt": "yuv420p10le",
    "color_range": "tv",
    "color_space": "bt2020nc",
    "color_transfer": "arib-std-b67",
    "color_primaries": "bt2020",
}
START = b"\0\0\0\1"
TIER = bytes.fromhex("2220000000901000000000b4")
SEI = bytes.fromhex("4e010601d080")
IDR = bytes.fromhex("2801ac18")
DATA = b"".join(
    START + unit
    for unit in (
        bytes.fromhex("460110"),
        bytes.fromhex("40010c01ffff") + TIER,
        bytes.fromhex("420101") + TIER,
        bytes.fromhex("4401c072"),
        SEI,
        IDR,
    )
)


class Hsp(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.path = Path(tmp.name) / "sample.HSP"
        self.tags = {
            "Make": "Panasonic",
            "Compression": 51176,
            "Orientation": 6,
            "Exif_0x9001": 256,
            "Exif_0x9002": 65536,
            "Exif_0x9005": len(DATA),
        }
        entries = (
            (0x103, 3, 1, 51176),
            (0x10F, 2, 10, 128),
            (0x111, 4, 1, 256 + 65536),
            (0x112, 3, 1, 6),
            (0x9001, 4, 1, 256),
            (0x9002, 4, 1, 65536),
            (0x9005, 4, 1, len(DATA)),
        )
        header = b"II*\0" + pack("<IH", 8, len(entries))
        header += b"".join(pack("<HHII", *entry) for entry in entries)
        header = header.ljust(128, b"\0") + b"Panasonic\0"
        header = header.ljust(256, b"\0") + pack(">III", 1, 6000, 4000)
        self.path.write_bytes(header.ljust(256 + 65536, b"\0") + DATA)

    def test_preserves_hlg_and_one_picture_then_applies_orientation_once(self):
        def render(args, **kwargs):
            self.assertEqual(args[0], "sips")
            self.assertIn("--matchTo", args)
            source = args[args.index("--out") - 1].read_bytes()
            self.assertIn(b"nclx" + pack(">HHHB", 9, 18, 9, 0), source)
            self.assertNotIn(b"irot", source)
            self.assertTrue(
                source.endswith(pack(">I", len(SEI)) + SEI + pack(">I", len(IDR)) + IDR)
            )
            image = Image.new("RGB", (1024, 683), "red")
            image.paste("blue", (512, 0, 1024, 683))
            image.save(args[-1])

        with (
            patch("hsp.subprocess.check_output", return_value=json.dumps({"streams": [SIGNAL]})),
            patch("hsp.subprocess.run", side_effect=render),
        ):
            with hsp.colorsync_source(self.path, self.tags) as (source, size):
                sample = hsp.colorsync_sample(source, size, self.tags["Orientation"])
            self.assertFalse(source.exists())
        self.assertEqual((sample.mode, sample.size), ("RGB", (32, 32)))
        self.assertEqual(sample.getpixel((16, 2)), (255, 0, 0))
        self.assertEqual(sample.getpixel((16, 30)), (0, 0, 255))

    def test_unrotated_system_crop_and_camera_verdict_stay_independent(self):
        directory = self.path.parent
        frame = Image.new("RGB", (32, 32), "red")
        frame.save(directory / "full.png")
        readback = Image.new("RGB", (17, 11), "red")
        readback.paste("blue", (0, 0, 5, 11))
        readback.save(directory / "full-metal.png")
        result = {
            "file": self.path.name,
            "full": [4000, 6000],
            "orientation": 6,
            "metalRegion": [7, 4, 17, 11],
            "errors": ["native HSP RGB MAE 4.36 > 3"],
            "metalMAE": [4.36, 1, 2],
        }

        def render(args, **kwargs):
            source = args[args.index("--out") - 1]
            self.assertNotIn(b"irot", source.read_bytes())
            offset = args.index("--cropOffset")
            self.assertEqual(args[offset + 1 : offset + 3], ["3976", "4"])
            extent = args.index("--cropToHeightWidth")
            self.assertEqual(args[extent + 1 : extent + 3], ["17", "11"])
            self.assertNotIn("-Z", args)
            readback.transpose(Image.Transpose.ROTATE_90).save(args[-1])

        with (
            patch("check.exif", return_value=self.tags),
            patch("hsp.subprocess.check_output", return_value=json.dumps({"streams": [SIGNAL]})),
            patch("hsp.colorsync_sample", return_value=frame),
            patch("system_detail.subprocess.run", side_effect=render),
        ):
            check.system_comparison(self.path, directory, result)
        self.assertEqual(result["systemMetalBox"], (4, 3976, 15, 3993))
        self.assertEqual(result["systemMetalReference"], "ColorSync HSP (sRGB)")
        self.assertEqual(result["systemMetalDifferences"], [])
        self.assertEqual(result["fullSystemMAE"], [0, 0, 0])
        row = matrix.record(result)
        self.assertEqual(row["systemMetalMAEMax"], 0)
        self.assertEqual(row["metalMAEMax"], 4.36)
        self.assertEqual(row["status"], "failed")

    def test_rejects_unexpected_rotation_in_an_untagged_crop(self):
        def render(args, **kwargs):
            exif = Image.Exif()
            exif[274] = 6
            Image.new("RGB", (11, 17)).save(args[-1], exif=exif)

        with (
            patch("system_detail.subprocess.run", side_effect=render),
            self.assertRaisesRegex(ValueError, "crop orientation"),
        ):
            check.system_detail.crop(
                self.path, self.path.with_suffix(".png"), (0, 0, 11, 17), 6, tagged=False
            )

    def test_native_region_is_cropped_after_tone_mapping_in_display_orientation(self):
        signal = json.dumps({"streams": [SIGNAL]})
        with patch("hsp.subprocess.check_output", side_effect=[signal, bytes(17 * 11 * 3)]) as run:
            size, patch_image = hsp.reference(self.path, self.tags, region=[7, 4, 17, 11])
        self.assertEqual(size, (4000, 6000))
        self.assertEqual(patch_image.size, (17, 11))
        command = run.call_args.args[0]
        filter_chain = command[command.index("-vf") + 1]
        self.assertIn("intent=perceptual,format=rgb24,transpose=clock,crop=17:11:7:4", filter_chain)
        self.assertNotIn("flags=area", filter_chain)

    def test_rejects_non_hsp_or_disagreeing_directory(self):
        with patch("hsp.subprocess.check_output") as probe:
            for changes in (
                {"Make": "other"},
                {"Orientation": 1},
                {"Compression": 1},
                {"Exif_0x9001": 257, "Exif_0x9005": len(DATA) - 1},
            ):
                with (
                    self.assertRaises(ValueError),
                    hsp.colorsync_source(self.path, {**self.tags, **changes}),
                ):
                    self.fail("Invalid source accepted")
            self.path.write_bytes(b"MM" + self.path.read_bytes()[2:])
            with self.assertRaises(ValueError), hsp.colorsync_source(self.path, self.tags):
                self.fail("Invalid source accepted")
            probe.assert_not_called()

    def test_rejects_inconsistent_signal_and_extent_before_colorsync(self):
        with patch("hsp.subprocess.run") as render, patch("hsp.subprocess.check_output") as probe:
            for changes in (
                {"width": 5998, "coded_width": 5998},
                {"coded_height": 4032},
                {"color_transfer": "smpte2084"},
                {"color_range": "pc"},
                {"color_space": "bt709"},
                {"color_primaries": "bt709"},
                {"pix_fmt": "yuv420p"},
            ):
                probe.return_value = json.dumps({"streams": [{**SIGNAL, **changes}]})
                with self.assertRaises(ValueError), hsp.colorsync_source(self.path, self.tags):
                    self.fail("Invalid source accepted")
            render.assert_not_called()

    def test_rejects_ambiguous_or_incomplete_annex_b(self):
        for bad in (b"", DATA[:-2], DATA + START + IDR, DATA + START + SEI, DATA[1:]):
            with self.assertRaises(ValueError):
                hsp._heif(bad, (6000, 4000))


if __name__ == "__main__":
    unittest.main()
