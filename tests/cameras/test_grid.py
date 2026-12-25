"""Offline tests for the Canon HDR-PQ native Metal reference."""

import json
import tempfile
import unittest
from base64 import b64encode
from pathlib import Path
from struct import pack
from unittest.mock import patch

import canon_pq
from PIL import Image


def binary(data):
    return "base64:" + b64encode(data).decode("ascii")


class CanonGrid(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.directory = Path(tmp.name)
        self.path = self.directory / "camera.CR3"
        self.tags = {"Orientation": 1, "HDR-PQ": 1}
        # Four 8x6 tiles. The last column and row have right/bottom padding.
        self.props = {
            b"GRID": pack(">IIHBBHH", 0, 4, 0, 1, 1, 13, 10),
            b"CISZ": pack(">III", 0, 8, 6),
            b"hvcC": b"\x01\x04" + bytes(14) + b"\xfe\xfa\xfa" + bytes(4),
            b"colr": b"nclx" + pack(">HHHB", 9, 16, 9, 128),
            b"pixi": bytes((0, 0, 0, 0, 3, 10, 10, 10)),
        }
        self.items = [pack(">I", 4) + bytes((38, 1, 160, i)) for i in range(4)]
        self.sample = b"".join(pack(">I", len(item)) + item for item in self.items)
        self.path.write_bytes(bytes(128) + self.sample)
        self.meta = {
            "Track1:TrackID": 1,
            "Track1:CompressorID": "CRAW",
            "Track1:ImageWidth": 13,
            "Track1:ImageHeight": 10,
            "Track1:SampleToChunk": binary(pack(">5I", 0, 1, 1, 1, 1)),
            "Track1:ChunkOffset64": binary(pack(">IIQ", 0, 1, 128)),
            "Track1:SampleSizes": binary(pack(">IIII", 0, 0, 1, len(self.sample))),
            "QuickTime:MediaDataOffset": 128,
            "QuickTime:MediaDataSize": len(self.sample),
        }
        self.decoded = []
        self.tile_size = (8, 6)

    def decode(self, args, **kwargs):
        self.assertEqual(args[0], "sips")
        self.assertIn("--matchTo", args)
        self.assertNotIn("-Z", args)
        data = args[-3].read_bytes()
        self.assertIn(self.props[b"colr"], data)
        self.assertIn(self.props[b"hvcC"], data)
        index = data[-1]
        self.assertTrue(data.endswith(self.items[index]))
        self.decoded.append(index)
        image = Image.new("RGB", self.tile_size)
        for y in range(image.height):
            for x in range(image.width):
                image.putpixel((x, y), (x + index % 2 * 8, y + index // 2 * 6, index))
        image.save(args[-1])

    def read(self, region=(6, 4, 7, 6), full=(13, 10)):
        data = pack(">I", 1) + b"".join(canon_pq.box(k, v) for k, v in self.props.items())
        self.meta["Track1:Unknown_HEVC"] = binary(data)
        with (
            patch("canon_pq.subprocess.check_output", return_value=json.dumps([self.meta])),
            patch("canon_pq.subprocess.run", side_effect=self.decode),
        ):
            return canon_pq.native_patch(self.path, self.tags, full, region, self.directory)

    def test_eos_1d_x_iii_high_tier_keeps_profile_and_ten_bit_signal(self):
        config = self.props[b"hvcC"]
        self.props[b"hvcC"] = b"\x01\x24" + config[2:]
        self.assertEqual(self.read().size, (7, 6))
        for invalid in (
            b"\x01\x25" + config[2:],
            b"\x01\x44" + config[2:],
            config[:17] + b"\xf8" + config[18:],
        ):
            self.props[b"hvcC"] = invalid
            with self.assertRaisesRegex(ValueError, "10-bit"):
                self.read()

    def test_row_major_intersections_keep_every_pixel_and_drop_padding(self):
        result = self.read()
        self.assertEqual((result.mode, result.size), ("RGB", (7, 6)))
        self.assertEqual(self.decoded, [0, 1, 2, 3])
        for y in range(4, 10):
            for x in range(6, 13):
                self.assertEqual(result.getpixel((x - 6, y - 4)), (x, y, x // 8 + 2 * (y // 6)))
        self.decoded.clear()
        self.assertEqual(self.read((8, 6, 5, 4)).getpixel((4, 3)), (12, 9, 3))
        self.assertEqual(self.decoded, [3])

    def test_wrong_orientation_sizes_and_out_of_bounds_regions_fail(self):
        for box in [(-1, 0, 1, 1), (0, 0, 0, 3), (12, 4, 2, 1), (7, 9, 1, 2)]:
            with self.subTest(box=box), self.assertRaises(ValueError):
                self.read(box)
        with self.assertRaises(ValueError):
            self.read(full=(16, 12))
        with patch.dict(self.tags, Orientation=6), self.assertRaises(ValueError):
            self.read()
        self.assertFalse(self.decoded)
        self.tile_size = (7, 6)
        with self.assertRaisesRegex(ValueError, "decoded Canon tile"):
            self.read()

    def test_bad_properties_and_ambiguous_or_truncated_sample_fail(self):
        for key, value in [
            (b"GRID", pack(">IIHBBHH", 0, 3, 0, 1, 1, 13, 10)),
            (b"CISZ", pack(">III", 0, 6, 6)),
            (b"CISZ", bytes(4)),
            (b"colr", b"nclx" + pack(">HHHB", 9, 18, 9, 128)),
            (b"pixi", bytes((0, 0, 0, 0, 3, 8, 8, 8))),
        ]:
            with (
                self.subTest(key=key),
                patch.dict(self.props, {key: value}),
                self.assertRaises(ValueError),
            ):
                self.read()
        for key, value in [
            ("Track1:ImageWidth", 12),
            ("QuickTime:MediaDataSize", len(self.sample) - 1),
            ("Track1:ChunkOffset64", binary(pack(">IIQ", 0, 1, 127))),
            ("Track1:SampleSizes", binary(pack(">IIII", 0, 0, 2, 48))),
            ("Track1:SampleSizes", binary(pack(">IIII", 0, 0, 1, len(self.sample) + 1))),
        ]:
            with (
                self.subTest(key=key),
                patch.dict(self.meta, {key: value}),
                self.assertRaises(ValueError),
            ):
                self.read()
        # Even a tile outside the requested region must stay within the camera track.
        self.path.write_bytes(bytes(128) + pack(">I", 65535) + self.sample[4:])
        with self.assertRaisesRegex(ValueError, "outside camera sample"):
            self.read((8, 6, 5, 4))
        self.assertFalse(self.decoded)


if __name__ == "__main__":
    unittest.main()
