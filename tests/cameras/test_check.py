"""Offline checks of the camera test oracle and the pinned manifests."""

import argparse
import hashlib
import json
import re
import tempfile
import unittest
from pathlib import Path
from struct import pack
from unittest import mock

import audit
import canon_pq
import catalog as raw_catalog
import check
import fetch
import heif_sdr
import hsp
import matrix
import repetitions
import window
from PIL import Image, ImageOps


class ServiceBudgets(unittest.TestCase):
    def test_first_repeat_and_optional_limits_are_independent(self):
        attempts = [
            {"metadata": 9.9, "thumbnail": 301, "preview": 800},
            {"metadata": 1, "thumbnail": 7, "preview": 149},
        ]
        limits = {"preview": (800, 150), "metadata": None, "thumbnail": None}
        self.assertEqual(check.overruns(attempts, limits), ["preview first >= 800 ms"])
        limits.update(metadata=(10, 1), thumbnail=(300, 8))
        self.assertEqual(
            check.overruns(attempts, limits),
            ["preview first >= 800 ms", "metadata repeat >= 1 ms", "thumbnail first >= 300 ms"],
        )

    def test_backend_timings_are_separate_and_absent_values_stay_unknown(self):
        result = {"file": "camera.HIF", "errors": []}
        before = matrix.record(result)
        result["previewStages"] = [
            {
                "readyMs": 500.1234,
                "pixelsMs": 25,
                "media": {"backend": "test", "decodeMs": 400, "queueWaitMs": 0},
            },
            {"readyMs": 2, "pixelsMs": 4, "media": None},
        ]
        row = matrix.record(result)
        self.assertEqual(before.keys(), row.keys())
        self.assertEqual(row["first.preview.readyMs"], 500.123)
        self.assertEqual(row["first.preview.decodeMs"], 400)
        self.assertEqual(row["first.preview.queueWaitMs"], 0)
        self.assertIsNone(row["first.preview.encodeMs"])
        self.assertIsNone(row["repeat.preview.decodeMs"])
        self.assertIsNone(row["first.preview.ms"])

    def test_invalid_limits_are_not_silently_disabled(self):
        self.assertEqual(check.positive_ms("0.25"), 0.25)
        for ms in ("nan", "inf", "0", "-1"):
            with self.assertRaises(argparse.ArgumentTypeError):
                check.positive_ms(ms)


class Dataset(unittest.TestCase):
    def test_edit_history_is_distinct_from_a_tool_marker(self):
        self.assertEqual(audit.history({"Software": "Ver.2.01"}), "no marker detected")
        self.assertEqual(audit.history({"XMPToolkit": "Adobe XMP Core"}), "review tool marker")
        self.assertEqual(
            audit.history({"HistoryChanged": ["/metadata", "/metadata"]}), "metadata history"
        )
        self.assertEqual(audit.history({"HistoryChanged": ["/metadata", "/"]}), "review changes")

    def test_public_raw_filters_include_known_camera_labels(self):
        for make, models in {
            "Sony": ["DSC-RX10M5", "ILX-LR1", "ILME-FX3"],
            "Ricoh": ["GR IIIx HDF", "GR IV Monochrome", "GR IV HDF"],
        }.items():
            for model in models:
                self.assertRegex(model, "(?i)^(?:" + raw_catalog.MODELS[make] + ")$")
        self.assertIsNone(re.fullmatch(raw_catalog.MODELS["Sony"], "DSC-RX10M3"))

    def test_rw2_full_sensor_includes_the_right_strip(self):
        tags = {"SensorWidth": 5280, "SensorHeight": 3904}
        for key, value in zip(("Left", "Top", "Right", "Bottom"), (12, 8, 5196, 3896)):
            tags[f"Sensor{key}Border"] = tags[f"Crop{key}"] = value
        self.assertEqual(check.frame_bounds(".RW2", tags, (5280, 3904)), (12, 8, 5196, 3896))
        self.assertIsNone(check.frame_bounds(".RW2", tags, (5184, 3888)))
        tags["CropRight"] = 5197
        with self.assertRaises(ValueError):
            check.frame_bounds(".RW2", tags, (5280, 3904))

    def test_full_size_secondary_jpeg_must_reach_the_viewer(self):
        size = (6000, 4000)
        case = {
            "cameraCrop": size,
            "full": size,
            "reference": "JpgFromRaw2",
            "referenceSize": size,
            "delivery": ["delivery=artifact kind=Developed origin=Some(RawSensor)"],
            "errors": [],
        }
        check.check_active(case, size)
        self.assertEqual(len(case["errors"]), 1)
        case.update(
            delivery=["delivery=artifact kind=Embedded origin=Some(EmbeddedPreview)"], errors=[]
        )
        check.check_active(case, size)
        self.assertEqual(case["errors"], [])

    def test_active_frames_require_exact_native_display_extents(self):
        files = [fetch.filename(row).name for row in fetch.select("active")]
        self.assertEqual(len(files), len(check.ACTIVE))
        self.assertEqual(
            {Path(n).suffix.upper() for n in files},
            {".RW2", ".ARW", ".RAF", ".ARQ", ".NEF", ".DNG"},
        )
        for name in files:
            w, h = check.ACTIVE[name]
            if name in check.LARGE:
                self.assertEqual((w, h), check.LARGE[name])
            for key in ("cameraCrop", "full"):
                case = {"cameraCrop": [w, h], "full": [w, h], "errors": []}
                check.check_active(case, (w, h))
                self.assertEqual(case["errors"], [])
                case[key] = [w + 2, h + 2]
                check.check_active(case, (w, h))
                self.assertEqual(len(case["errors"]), 1)

    def test_rw2_secondary_jpeg_is_checked_at_its_own_size(self):
        sizes = check.camera_jpegs(
            {
                "JpgFromRaw": "(Binary data 662519 bytes)",
                "JpgFromRaw2": "(Binary data 5996032 bytes)",
            }
        )
        self.assertEqual(max(sizes, key=sizes.get), "JpgFromRaw2")
        self.assertEqual(
            check.frame_bounds(
                ".RW2",
                {
                    "SensorLeftBorder": 4,
                    "SensorTopBorder": 4,
                    "SensorRightBorder": 5780,
                    "SensorBottomBorder": 4340,
                    "CropLeft": 724,
                    "CropRight": 5060,
                    "CropTop": 4,
                    "CropBottom": 4340,
                },
                (5776, 4336),
            ),
            (720, 0, 5056, 4336),
        )

    def test_related_revision_requires_the_pinned_full_result_and_keeps_the_gap(self):
        rules = fetch.rows("related.csv")
        targets = fetch.rows("targets.csv")
        catalog = {fetch.filename(r).name: r for r in fetch.select("all")}
        cases = [
            {
                "file": r["file"],
                "sha256": catalog[r["file"]]["sha256"],
                "make": r["brand"],
                "model": r["relatedModel"],
                "errors": ["color"],
                "full": [1, 1],
            }
            for r in rules
        ]
        gaps = list(matrix.gaps(cases, targets))
        related = [g for g in gaps if g["relatedFile"]]
        self.assertCountEqual([g["relatedFile"] for g in related], [r["file"] for r in rules])
        self.assertTrue(all(g["relatedResult"] == "failed" for g in related))
        self.assertFalse(list(matrix.related_cases([cases[0] | {"full": None}])))
        for patch in ({"model": "wrong"}, {"sha256": "wrong"}, {"make": ""}, {"make": None}):
            with self.assertRaises(ValueError):
                list(matrix.related_cases([cases[0] | patch]))

    def test_hdr_active_extents_and_reference_pairs(self):
        names = {fetch.filename(r).name for r in fetch.select("hdr")}
        self.assertEqual(
            names, check.HDR.keys() | {fetch.PAIRS[n] for n in check.HDR if n in fetch.PAIRS}
        )
        self.assertEqual(len(check.HDR), 11)
        for native in check.HDR.values():
            case = {"thumbnail": [512, 341], "preview": [1620, 1080], "full": list(native)}
            for change in [
                {},
                {"preview": [1664, 1080]},
                {"full": [1620, 1080]},
                {"thumbnail": [320, 212]},
            ]:
                probe = dict(case, errors=[], **change)
                check.check_hdr(probe, native, True)
                self.assertEqual(bool(probe["errors"]), bool(change))

    def test_hdr_window_requires_the_selected_preview_not_a_full_grid(self):
        hdr = [r for r in fetch.rows("window.csv") if r["file"] in check.HDR]
        self.assertEqual(len(hdr), 3)
        for row in hdr:
            w, h = check.HDR[row["file"]]
            sequence = [
                {"sample": 1, "pixels": "1620x1080", "frame_proxy_ms": 104},
                {"metadata": 1},
                {
                    "full": 1,
                    "pixels": f"{w}x{h}",
                    "full_proxy_ms": 901,
                    "tiles": 1,
                    "bytes": w * h * 4,
                },
            ]
            self.assertEqual(window.check_sequence([row], sequence, True), [])
            sequence[0]["pixels"] = f"{w}x{h}"
            self.assertTrue(window.check_sequence([row], sequence, True))

    def test_canon_pq_preview_preserves_payload_and_distinguishes_padding(self):
        box = canon_pq.box
        payload = b"example"
        properties = (
            box(b"CISZ", pack(">III", 0, 1664, 1080))
            + box(b"hvcC", b"codec parameters")
            + box(b"pixi", bytes(4) + bytes([3, 10, 10, 10]))
            + box(b"colr", b"nclx" + pack(">HHHB", 9, 16, 9, 128))
            + box(b"IMGD", pack(">I", len(payload)) + payload)
        )

        def sample(width, body):
            header = pack(">IHHHHI", 1 << 24, 2, width, 1080, 65535, len(body))
            return box(b"PRVW", header + body)

        valid = sample(1620, properties)
        wrapped, coded, active = canon_pq.preview(b"prefix" + valid)
        self.assertEqual((coded, active), ((1664, 1080), (1620, 1080)))
        self.assertEqual(canon_pq.properties(wrapped)[b"mdat"], payload)
        self.assertIn(box(b"hvcC", b"codec parameters"), wrapped)
        for bad in (
            b"",
            valid[:-1],
            sample(2000, properties),
            sample(1620, properties + box(b"IMGD", payload)),
            sample(1620, properties.replace(b"nclx", b"prof")),
            sample(1620, properties[:-1]),
            sample(1620, properties.replace(b"IMGD", b"free")),
        ):
            with self.assertRaises(ValueError):
                canon_pq.preview(bad)

    def test_container_matches_the_actual_camera_format(self):
        audit.verify_container("image.JPG", {"FileType": "JPEG"})
        audit.verify_container("image.HIF", {"FileType": "HEIF"})
        audit.verify_container("image.HSP", {"FileType": "TIFF", "Compression": 51176})
        audit.verify_container("image.DNG", {"FileType": "DNG", "DNGVersion": "1.4.0.0"})
        for compression in (13, 14):
            audit.verify_container(
                "image.NEF",
                {"FileType": "NRW", "Compression": 34713, "NEFCompression": compression},
            )
        for name, tags in [
            ("export.DNG", {"FileType": "JPEG", "Software": "Picasa"}),
            ("missing-version.DNG", {"FileType": "DNG"}),
            ("plain.HSP", {"FileType": "TIFF", "Compression": 1}),
            ("coolpix.NEF", {"FileType": "NRW", "Compression": 1}),
            ("renamed.HIF", {"FileType": "JPEG"}),
        ]:
            with self.assertRaisesRegex(ValueError, "Unexpected container"):
                audit.verify_container(name, tags)

    def test_jpeg_dimensions_are_checked_before_orientation(self):
        tags = {"FileType": "JPEG", "ImageWidth": 6000, "ImageHeight": 4000, "Orientation": 8}
        audit.verify_container(
            "portrait.JPG", dict(tags, ExifImageWidth=6000, ExifImageHeight=4000)
        )
        for width, height in [(4000, 6000), (6000, 3000), (3000, 2000)]:
            with self.assertRaisesRegex(ValueError, "vs EXIF"):
                audit.verify_container(
                    "resized.JPG", dict(tags, ExifImageWidth=width, ExifImageHeight=height)
                )

    def test_mpf_extents_are_reviewed_without_following_offsets(self):
        tags = {
            "MPImage1:MPImageStart": 0,
            "MPImage1:MPImageLength": 80,
            "MPImage2:MPImageStart": 80,
            "MPImage2:MPImageLength": 20,
        }
        self.assertEqual(audit.mpf_errors(tags, 100), [])
        self.assertEqual(audit.mpf_errors(tags, 99), ["MPImage2"])
        self.assertEqual(audit.mpf_errors(tags, 79), ["MPImage1", "MPImage2"])
        for invalid in [None, -1, 0, True, "20", 2**64]:
            tags["MPImage2:MPImageLength"] = invalid
            self.assertEqual(audit.mpf_errors(tags, 100), ["MPImage2"])

    def test_manifests(self):
        all_rows = fetch.select("all")
        paths = {fetch.filename(r) for r in all_rows}
        self.assertLessEqual(fetch.LIMITATIONS.keys(), {p.name for p in paths})
        self.assertEqual(len(paths), len(all_rows))
        self.assertEqual(len({r["sha256"] for r in all_rows}), len(all_rows))
        self.assertEqual(
            fetch.select("public"),
            [r for r in all_rows if not r.get("url", "").startswith("archive/")],
        )
        for raw, reference in check.PAIRS.items():
            self.assertIn(fetch.ROOT / raw, paths)
            self.assertIn(fetch.ROOT / reference, paths)
        for row in all_rows:
            self.assertRegex(row["sha256"], r"^[a-f0-9]{64}$")
            self.assertIn(fetch.filename(row).parent, (fetch.ROOT, fetch.ROOT.parent))
        sample = fetch.select("smoke")
        self.assertEqual({r["id"] for r in sample if "id" in r}, fetch.SMOKE_RAW)
        self.assertEqual({r["file"] for r in sample if "file" in r}, fetch.SMOKE_NATIVE)
        brands = {r["make"].upper().split()[0] for r in sample if "id" in r}
        for ext in (".JPG", ".HIF"):
            self.assertEqual(
                {
                    r["make"].upper().split()[0]
                    for r in sample
                    if fetch.filename(r).suffix.upper() == ext
                },
                brands if ext == ".JPG" else {"SONY", "CANON", "FUJIFILM", "NIKON"},
            )
        self.assertEqual(len(brands), 7)

    def test_commons_sources_have_credits(self):
        credits = fetch.rows("commons.csv")
        names = {
            r["file"]
            for r in fetch.rows("native.csv")
            if r["source"].startswith("https://commons.wikimedia.org/")
        }
        self.assertEqual(names, {r["file"] for r in credits})
        self.assertEqual(len(credits), len(names))
        for credit in credits:
            self.assertTrue(credit["author"] and credit["title"] and credit["license"])
            if credit["license"] != "Public domain":
                self.assertTrue(credit["licenseUrl"].startswith("https://creativecommons.org/"))

    def test_representatives_preserve_paired_inputs_and_recording_modes(self):
        catalog = {fetch.filename(r).name: r for r in fetch.select("all")}
        protected = set(fetch.LIMITATIONS)
        for scope in ("smoke", "regression", "directions", "pairs", "window"):
            protected.update(fetch.filename(r).name for r in fetch.select(scope))
        protected.update({"2710.RW2", "2711.RW2", "2712.RW2", "2713.RW2", "2612.CR2", "3329.CR2"})
        self.assertEqual(len(fetch.REGIONAL_PAIRS), len(fetch.rows("regional-pairs.csv")))
        for scope in ("previews", "representative"):
            selected = {fetch.filename(r).name for r in fetch.select(scope)}
            pairs = fetch.replacements(scope)
            self.assertEqual(set(catalog) - selected, set(pairs))
            self.assertLessEqual(set(pairs.values()) | protected, selected)
            for omit, keep in pairs.items():
                a, b = catalog[omit], catalog[keep]
                ext = Path(omit).suffix.upper()[1:]
                self.assertEqual(ext, Path(keep).suffix.upper()[1:])
                self.assertEqual(a["make"], b["make"])
                brand = a["make"].upper().split()[0]
                # Canon's raw.pixls.us catalog omits the make prefix in EXIF.
                prefix = "Canon " if brand == "CANON" and "id" in a else ""
                self.assertEqual(
                    fetch.regional_model(brand, prefix + a["model"], ext),
                    fetch.regional_model(brand, prefix + b["model"], ext),
                )
                if scope == "representative":
                    self.assertEqual(a.get("mode"), b.get("mode"))

    def test_repetition_selection_preserves_failures_and_distinct_modes(self):
        from collections import defaultdict

        tags = defaultdict(str)
        first = {"file": "one.RAF", "errors": [], "mode": "uncompressed", "orientation": 1}
        other = dict(first, file="two.RAF", mode="compressed")

        def key(r, full=False):
            return repetitions.profile(r, {}, tags, full)

        self.assertEqual(key(first), key(other))
        self.assertNotEqual(key(first, True), key(other, True))
        color_failure = dict(first, errors=["full RGB MAE 4.2 > 3"])
        self.assertEqual(key(first), key(color_failure))
        self.assertNotEqual(key(first, True), key(color_failure, True))
        patch_failure = dict(first, errors=["native HEIF RGB MAE 3.03 > 3"])
        self.assertEqual(key(first), key(patch_failure))
        self.assertNotEqual(key(first, True), key(patch_failure, True))
        self.assertNotEqual(key(color_failure, True), key(patch_failure, True))
        self.assertNotIn("_PAN0976.HSP", fetch.replacements("representative"))
        for new in (
            {"orientation": 6},
            {"errors": ["thumbnail RGB MAE 9 > 8"]},
            {"cameraCrop": [2000, 2000]},
            {"capture": {"iso": "100"}},
        ):
            self.assertNotEqual(key(first), key(dict(other, **new)))
        for field in ("Software", "ProfileDescription", "BitDepth"):
            original = key(first)
            tags[field] = "changed"
            self.assertNotEqual(original, key(first))

    def test_regional_matching_requires_same_format_and_camera_settings(self):
        base = {
            "Make": "Canon",
            "Model": "Canon EOS 200D",
            "Orientation": 1,
            "RecordMode": 6,
            "BitsPerSample": 8,
            "ExifImageWidth": 6000,
            "ExifImageHeight": 4000,
        }
        other = dict(base, Model="Canon EOS Kiss X9")
        tags = {"a.CR2": base, "b.CR2": other}
        audit.verify_regional("a.CR2", "b.CR2", tags)
        for field, value in [
            ("Model", "Canon EOS 250D"),
            ("RecordMode", 7),
            ("Orientation", 8),
            ("BitsPerSample", 12),
            ("ExifImageWidth", None),
        ]:
            with self.assertRaises(ValueError):
                audit.verify_regional(
                    "a.CR2", "b.CR2", {"a.CR2": base, "b.CR2": dict(other, **{field: value})}
                )

    def test_regional_coverage_never_fills_a_different_format_or_revision(self):
        case = {
            "file": "a.RW2",
            "make": "Panasonic",
            "model": "DC-FZ80",
            "errors": ["decode failed"],
            "sha256": "verified",
        }
        target = {"brand": "PANASONIC", "model": "DC-FZ85", "format": "RW2", "source": "manual"}
        self.assertFalse(list(matrix.gaps([case], [target])))
        self.assertEqual(len(list(matrix.gaps([case], [target], exact=True))), 1)
        self.assertEqual(len(list(matrix.gaps([dict(case, file="a.JPG")], [target]))), 1)
        variants = [dict(target, model=m) for m in ("DC-FZ82D", "DC-FZ85D")]
        (gap,) = matrix.gaps([case], variants)
        self.assertEqual((gap["model"], gap["targetModels"]), ("DC-FZ80D", "DC-FZ82D | DC-FZ85D"))
        pair = [case, dict(case, file="b.RW2", model="DC-FZ82", errors=[])]
        (group,) = matrix.models(pair, [target], by_format=True)
        self.assertEqual(
            (group["photos"], group["passed"], group["observedModels"]), (2, 1, "DC-FZ80 | DC-FZ82")
        )
        self.assertEqual(len(list(matrix.models(pair, [], exact=True))), 2)
        self.assertEqual(fetch.regional_model("PANASONIC", "DC-FZ85", "HIF"), "DC-FZ85")

    def test_lumix_d_revision_aliases_preserve_format_and_generation(self):
        for ext in ("RW2", "JPG"):
            self.assertEqual(fetch.regional_model("PANASONIC", "DC-G99D", ext), "DC-G95D")
            self.assertNotEqual(fetch.regional_model("PANASONIC", "DC-G99", ext), "DC-G95D")
        self.assertEqual(fetch.regional_model("PANASONIC", "DC-G99D", "HIF"), "DC-G99D")

    def test_containers_include_the_paired_jpeg_oracles(self):
        cases = fetch.select("containers")
        self.assertEqual(len(cases), 8)
        self.assertEqual({fetch.filename(r).suffix.upper() for r in cases}, {".HSP", ".X3F"})
        restored = {fetch.filename(row).name for row in fetch.downloads("containers")}
        self.assertTrue({"sigma_sd_quattro_h.JPG", "sigma_sd_quattro_h_29.JPG"} <= restored)

    def test_hsp_oracle_requires_an_exact_primary_extent(self):
        tags = {"Exif_0x9001": 24, "Exif_0x9002": 65536, "Exif_0x9005": 4}
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "sample.HSP"
            path.write_bytes(bytes(24 + 65536) + b"data")
            self.assertEqual(hsp.payload(path, tags), b"data")
            for key, value in tags.items():
                for bad in (0, -1, value + 1, None):
                    with self.assertRaises(ValueError):
                        hsp.payload(path, {**tags, key: bad})

    def test_x3f_full_requires_oriented_native_dimensions(self):
        tags = {"ImageWidth": 6192, "ImageHeight": 4128, "Orientation": 8}
        for size, accepted in [([4128, 6192], True), ([2064, 3096], False), ([6192, 4128], False)]:
            result = {"file": "sigma.X3F", "full": size, "errors": []}
            check.check_crop(result, tags)
            self.assertEqual(not result["errors"], accepted)
            self.assertEqual(result["nativeSize"], [4128, 6192])

    def test_sony_grid_requires_explicit_limited_range_and_unique_tiles(self):
        tags = {**heif_sdr.COLOR, "CompatibleBrands": ["heix", "SHIF"]}
        self.assertTrue(heif_sdr.limited(tags))
        for key in tags:
            self.assertFalse(heif_sdr.limited({k: v for k, v in tags.items() if k != key}))
        self.assertFalse(heif_sdr.limited({**tags, "VideoFullRangeFlag": 1}))
        grid = {
            "width": 90,
            "height": 64,
            "coded_width": 128,
            "coded_height": 64,
            "nb_tiles": 2,
            "horizontal_offset": 0,
            "vertical_offset": 0,
            "subcomponents": [
                {"stream_index": i, "tile_horizontal_offset": i * 64, "tile_vertical_offset": 0}
                for i in (0, 1)
            ],
        }
        size, layout = heif_sdr.layout(grid)
        self.assertEqual(size, (90, 64))
        self.assertIn("layout=0_0|64_0,crop=90:64:0:0", layout)
        for change in [
            {"width": 129},
            {"horizontal_offset": 1},
            {"nb_tiles": 3},
            {"subcomponents": [grid["subcomponents"][0]] * 2},
        ]:
            with self.assertRaises(ValueError):
                heif_sdr.layout({**grid, **change})
        # Container irot is in counter-clockwise quarter turns, independent of EXIF.
        rgb = Image.new("RGB", (32, 32))
        rgb.putpixel((0, 0), (255, 0, 0))
        probe = json.dumps({"stream_groups": [{"components": [grid]}]})
        with mock.patch.object(
            heif_sdr.subprocess, "check_output", side_effect=[probe, rgb.tobytes()]
        ):
            _, size, frame = heif_sdr.reference(Path("input.hif"), {**tags, "Rotation": 1})
        self.assertEqual(size, (64, 90))
        self.assertEqual(frame.getpixel((0, 31)), (255, 0, 0))

    def test_sony_camera_and_system_reference_use_the_recorded_origin(self):
        tags = {
            "DefaultCropOrigin": "8 8",
            "DefaultCropSize": "7952 5304",
            "SonyCropTopLeft": "0 422",
            "SonyCropSize": "7952 4472",
        }
        self.assertEqual(check.frame_bounds(".ARW", tags, (7952, 5304)), (0, 414, 7952, 4886))
        self.assertIsNone(check.frame_bounds(".ARW", tags, (1920, 1080)))
        self.assertIsNone(check.frame_bounds(".ARW", {}, (7952, 5304)))
        with self.assertRaises(ValueError):
            check.frame_bounds(".ARW", {**tags, "SonyCropTopLeft": "0 2000"}, (7952, 5304))

    def test_system_comparison_cannot_clear_a_camera_mismatch(self):
        frame = Image.new("RGB", (32, 32))
        result = {
            "full": [6000, 4000],
            "delivery": ["delivery=artifact kind=Developed origin=Some(RawSensor)"],
            "errors": ["full RGB MAE 14 > 3"],
        }
        with (
            tempfile.TemporaryDirectory() as tmp,
            mock.patch.object(check, "colorsync", return_value=("sRGB", (1024, 683), frame)),
        ):
            frame.save(Path(tmp) / "full.png")
            check.system_comparison(Path("file.RAF"), Path(tmp), result)
        self.assertEqual(result["systemDifferences"], [])
        self.assertEqual(result["fullSystemMAE"], [0, 0, 0])
        self.assertEqual(result["errors"], ["full RGB MAE 14 > 3"])

    def test_dng_without_jpeg_identifies_the_system_reference(self):
        frame = Image.new("RGB", (32, 32))
        with mock.patch.object(check, "colorsync", return_value=("sRGB", (1024, 576), frame)):
            kind, size, observed = check.reference(
                Path("frame.DNG"), {"DefaultCropSize": "1920 1080"}
            )
            self.assertIn("DNG system rendering", kind)
            self.assertIs(observed, frame)
            self.assertEqual(size, (1024, 576))
            with self.assertRaises(ValueError):
                check.reference(Path("frame.NEF"), {})

    def test_large_photos_require_all_native_pages_and_tiles(self):
        photos = fetch.select("large")
        self.assertEqual(len(photos), 45)
        self.assertEqual([fetch.filename(r).name for r in photos], list(check.LARGE))
        self.assertTrue(all(w * h > 64 * 1024 * 1024 for w, h in check.LARGE.values()))
        expected = check.LARGE["fujifilm_gfx_100_ii.JPG"]
        case = {"full": expected, "pages": 9, "tiles": 108, "firstPageMs": 123}
        for patch_values in [
            {},
            {"pages": 8},
            {"tiles": 107},
            {"full": (11000, 8700)},
            {"full": (8735, 11648)},
            {"full": (8746, 11662)},
            {"firstPageMs": float("nan")},
            {"pageMs": [11] * 8},
            {"pageMs": [10] * 8 + [0]},
        ]:
            result = {**case, **patch_values, "errors": []}
            check.check_large(result, expected)
            self.assertEqual(bool(result["errors"]), bool(patch_values), patch_values)

    def test_window_counts_only_the_loaded_native_region(self):
        fixture = [{"file": "large", "width": "8736", "height": "11648"}]
        preview = {"sample": 1, "pixels": "3072x4096", "frame_proxy_ms": 120}
        full = {
            "full": 1,
            "pixels": "8736x11648",
            "paged": "true",
            "region": "2048x1024",
            "bytes": 8388608,
            "tiles": 2,
            "full_proxy_ms": 451,
        }
        for change in [
            {},
            {"paged": "false"},
            {"tiles": 3},
            {"bytes": 0},
            {"region": "8192x1024"},
            {"pixels": "11648x8736"},
        ]:
            sequence = [preview, {**full, **change}, {"metadata": 1}]
            self.assertEqual(bool(window.check_sequence(fixture, sequence)), bool(change))

    def test_window_rss_checks_the_process_in_bytes(self):
        peak = 2560 * 1024**2
        self.assertFalse(window.check_memory({"peakRss": peak}, 2560))
        for value in [None, 0, peak + 1]:
            self.assertTrue(window.check_memory({"peakRss": value}, 2560))

    def test_heif_placeholder_requires_timely_native_replacement(self):
        cases = [{"file": "parallel.HIF", "width": "1920", "height": "1280"}]
        base = {"sample": 1, "pixels": "512x342", "frame_proxy_ms": 130}
        full = {
            "full": 1,
            "pixels": "1920x1280",
            "tiles": 4,
            "bytes": 1920 * 1280 * 4,
            "full_proxy_ms": 200,
        }
        for photo, start, end, valid in (
            (cases, base, full, True),
            (cases, base, full | {"full_proxy_ms": 800}, False),
            (cases, base, full | {"pixels": "512x342"}, False),
            (cases, base | {"pixels": "512x288"}, full, False),
            (cases, base | {"pixels": "128x85"}, full, False),
            ([cases[0] | {"file": "regular.JPG"}], base, full, False),
        ):
            errors = window.check_sequence(photo, [start, {"metadata": 1}, end], True)
            self.assertEqual(not errors, valid)

    def test_real_window_selection_and_geometry(self):
        cases = fetch.rows("window.csv")
        photos = fetch.select("window")
        self.assertEqual(
            [case["file"] for case in cases], [fetch.filename(row).name for row in photos]
        )
        self.assertEqual(len({row["make"].upper().split()[0] for row in photos}), 7)
        self.assertTrue(all(r in fetch.select("public") for r in photos))
        restored = {fetch.filename(row).name for row in fetch.downloads("window")}
        self.assertTrue({"sigma_fp.JPG", "ricoh_gr_iii_22.JPG"} <= restored)
        fixture = [{"file": "portrait", "width": "4000", "height": "6000"}]
        samples = [
            {"sample": 1, "pixels": "2731x4096", "frame_proxy_ms": 97},
            {
                "full": 1,
                "pixels": "4000x6000",
                "tiles": 24,
                "bytes": 96000000,
                "full_proxy_ms": 510,
            },
            {"metadata": 1},
        ]
        self.assertEqual(window.check_sequence(fixture, samples), [])
        for index, patch in [
            (0, {"pixels": "4096x2731"}),
            (0, {"pixels": "80x120"}),
            (0, {"frame_proxy_ms": 800}),
            (1, {"bytes": 96000001}),
            (1, {"pixels": "6000x4000"}),
            (1, {"tiles": 0}),
            (2, {"metadata": 2}),
        ]:
            broken = samples.copy()
            broken[index] = {**samples[index], **patch}
            self.assertTrue(window.check_sequence(fixture, broken, True), patch)
        self.assertTrue(window.check_sequence(fixture, samples + samples))

    def test_regression_has_public_pairs_and_all_brands(self):
        cases = fetch.select("regression")
        names = {fetch.filename(r).name for r in cases}
        self.assertTrue(fetch.REGRESSION <= names)
        self.assertTrue(all(r in fetch.select("public") for r in cases))
        self.assertTrue(all(fetch.PAIRS[n] in names for n in names if n in fetch.PAIRS))
        self.assertLessEqual(
            {"3382.CR3", "fujifilm_gfx_50r.JPG", "2428.CR2", "sony_ilce_1.HIF"}, names
        )
        self.assertEqual(len(names), 21)
        self.assertEqual(
            {
                fetch.DIRECTIONS[n]["orientation"]
                for n in names
                if "orientation" in fetch.DIRECTIONS.get(n, {})
            },
            {1, 3, 6, 8},
        )
        for ext, brands in [(".JPG", 7), (".HIF", 4)]:
            self.assertEqual(
                len({r["make"] for r in cases if fetch.filename(r).suffix.upper() == ext}), brands
            )

    def test_native_tiff_requires_the_camera_rgb_strip(self):
        images = fetch.select("tiff")
        self.assertTrue({"nikon_z_6.tif", "nikon_d850.tif"} <= {r["file"] for r in images})
        self.assertTrue(all(r in fetch.select("public") for r in images))
        tags = {
            "ImageWidth": 100,
            "ImageHeight": 40,
            "Compression": 1,
            "StripOffsets": 1024,
            "StripByteCounts": 12000,
            "FileSize": 13024,
            "Quality": "RGB    ",
            "PhotometricInterpretation": 2,
            "BitsPerSample": "8 8 8",
        }
        audit.verify_nikon_strip("d850.tif", tags)
        for patch in (
            {"ImageWidth": 160},
            {"FileSize": 13023},
            {"StripOffsets": "20 33"},
            {"Compression": 6},
            {"Quality": "RAW"},
            {"BitsPerSample": "16 16 16"},
        ):
            with self.assertRaises(ValueError):
                audit.verify_nikon_strip("d850.tif", tags | patch)

    def test_native_jpeg_scope_stays_public_and_complete(self):
        photos = fetch.select("jpeg")
        self.assertEqual(
            photos,
            [r for r in fetch.select("all") if fetch.filename(r).suffix.upper() in fetch.JPEG],
        )
        self.assertTrue(all(not r["url"].startswith("archive/") for r in photos))
        self.assertIn("wiki155230938.JPG", {r["file"] for r in photos})

    def test_camera_outputs_and_pairs(self):
        heif = fetch.select("heif")
        selected = {r["file"] for r in heif}
        self.assertEqual(
            selected,
            {
                fetch.filename(r).name
                for r in fetch.select("all")
                if fetch.filename(r).suffix.upper() in fetch.HEIF
            },
        )
        self.assertLessEqual(
            {
                "cr6ii_sm2.hif",
                "JAM07897.HIF",
                "_DSF2538.HIF",
                "20240525_162308_IMG_0009.HIF",
                "P1031554.HIF",
                "P1001091.HIF",
                "DSC_0040.HIF",
                "DSC00899.HEIF",
                "DSC01419.HIF",
                "IMG-20231005-0685.hif",
            },
            selected,
        )
        self.assertTrue(all(fetch.filename(r).suffix.upper() in fetch.HEIF for r in heif))
        nonraw = fetch.select("nonraw")
        self.assertTrue(
            {".HIF", ".JPG", ".HEIF", ".HSP", ".TIF"}
            <= {fetch.filename(r).suffix.upper() for r in nonraw}
            <= fetch.NONRAW
        )
        detail = fetch.select("detail")
        self.assertEqual(len(detail), len(nonraw) + len(fetch.PAIRS))
        self.assertEqual(
            {r["file"] for r in detail}, {r["file"] for r in nonraw} | set(fetch.PAIRS)
        )
        self.assertEqual(len(fetch.PAIRS), len(fetch.rows("pairs.csv")))
        pairs = {r["file"]: r for r in fetch.select("pairs")}
        self.assertEqual(set(pairs), set(fetch.PAIRS) | set(fetch.PAIRS.values()))
        self.assertEqual(len({r["make"].split()[0].upper() for r in pairs.values()}), 7)
        for raw, reference in fetch.PAIRS.items():
            self.assertNotIn(fetch.filename(pairs[raw]).suffix.upper(), fetch.NONRAW)
            self.assertIn(pairs[reference], nonraw)
            self.assertEqual(pairs[raw]["model"], pairs[reference]["model"])

    def test_real_directions_cover_both_orientations_per_brand_and_heif_rotation(self):
        fixtures = fetch.select("directions")
        self.assertEqual({row["file"] for row in fixtures}, set(fetch.DIRECTIONS))
        brands = {}
        for row in fixtures:
            name = row["file"]
            if name not in fetch.PAIRS:
                continue
            target = fetch.DIRECTIONS[name]
            self.assertEqual(target, fetch.DIRECTIONS[fetch.PAIRS[name]])
            brands.setdefault(row["make"].upper().split()[0], set()).add(target["orientation"])
        self.assertEqual(len(brands), 7)
        self.assertTrue(all({1, 8} <= values for values in brands.values()))
        self.assertEqual(
            {t["orientation"] for t in fetch.DIRECTIONS.values() if "orientation" in t},
            {1, 3, 6, 8},
        )
        self.assertEqual(
            {t["rotation"] for t in fetch.DIRECTIONS.values() if "rotation" in t}, {0, 1, 3}
        )
        check.verify_direction("DSC03385.HIF", None, 0)
        check.verify_direction("IMG-20231005-0685.hif", 8, 1)
        with self.assertRaisesRegex(ValueError, "rotation"):
            check.verify_direction("DSC03385.HIF", None, None)
        with self.assertRaisesRegex(ValueError, "orientation"):
            check.verify_direction("ricoh_gr_iii_22.JPG", 8, None)

    def test_pairing_rejects_missing_data_and_adjacent_exposures(self):
        tags = {
            "Make": "SONY",
            "Model": "ILCE-7RM6",
            "DateTimeOriginal": "2026:07:15 15:22:27",
            "ISO": 100,
            "ExposureTime": "1/58",
            "Orientation": 8,
            "FNumber": 5.6,
        }
        check.verify_capture("pair.JPG", tags, tags)
        for other in (
            dict(tags, ISO=None),
            dict(tags, Orientation=6),
            dict(tags, DateTimeOriginal="2026:07:15 15:22:28"),
        ):
            with self.assertRaisesRegex(ValueError, "Capture mismatch"):
                check.verify_capture("pair.JPG", tags, other)

    def test_recheck_requires_same_bytes_and_replaces_whole_cases_including_failures(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, new = Path(tmp) / "base.json", Path(tmp) / "recheck.json"
            good = {"file": "a.JPG", "sha256": "abc", "full": [6000, 4000], "errors": []}
            fail = {"file": "a.JPG", "sha256": "abc", "errors": ["full delivery: rejected"]}
            base.write_text(json.dumps({"results": [good]}))
            new.write_text(json.dumps({"results": [fail]}))
            self.assertEqual(matrix.rechecked([base, new]), [{**fail, "report": new.name}])
            for case in [{"sha256": "other"}, {"file": "other"}, {"errors": []}]:
                new.write_text(json.dumps({"results": [{**fail, **case}]}))
                with self.assertRaises(ValueError):
                    matrix.rechecked([base, new])

    def test_delivery_requires_capture_and_both_attempts(self):
        attempt = {"metadata": 0.01, "thumbnail": 2, "preview": 0.4}
        for field in ("metadata", "thumbnail", "preview", "full"):
            probe = {
                "capture": {"cameraModel": "test"},
                "thumbnail": [512, 341],
                "preview": [1620, 1080],
                "full": [6000, 4000],
                "ms": [{**attempt, "full": 701}, attempt.copy()],
                "errors": [],
            }
            check.check_delivery(probe, True)
            self.assertEqual(probe["errors"], [])
            entry = probe["ms"][0 if field == "full" else 1]
            entry.pop(field)
            check.check_delivery(probe, True)
            self.assertTrue(probe["errors"][0].startswith(field))
            for bad in (float("inf"), float("nan"), -1, "2", True):
                entry[field] = bad
                with self.assertRaises(ValueError):
                    check.check_delivery(probe, True)

    def test_supplements_must_be_new_and_match_the_pinned_bytes(self):
        with tempfile.TemporaryDirectory() as tmp:
            base, new = Path(tmp) / "base.json", Path(tmp) / "extra.json"
            a, b = fetch.select("hdr")[:2]

            def case(row):
                return {
                    "file": fetch.filename(row).name,
                    "sha256": row["sha256"],
                    "full": [6000, 4000],
                    "errors": [],
                }

            base.write_text(json.dumps({"results": [case(a)]}))
            new.write_text(json.dumps({"results": [case(b)]}))
            self.assertEqual(len(matrix.rechecked([base], [new])), 2)
            for bad in [case(a), dict(case(b), sha256="changed"), dict(case(b), file="unlisted")]:
                new.write_text(json.dumps({"results": [bad]}))
                with self.assertRaises(ValueError):
                    matrix.rechecked([base], [new])

    def test_ricoh_prefers_full_subifd_over_duplicate_makernote_preview(self):
        sizes = check.camera_jpegs(
            {
                "PreviewImage": "(Binary data 56474 bytes)",
                "Pentax:PreviewImage": "(Binary data 56474 bytes)",
                "SubIFD1:PreviewImage": "(Binary data 6162608 bytes)",
                "ThumbnailImage": "(Binary data 9999999 bytes)",
            }
        )
        self.assertEqual(max(sizes, key=sizes.get), "SubIFD1:PreviewImage")
        self.assertNotIn("PreviewImage", sizes)

    def test_missing_models_and_failed_files_stay_visible(self):
        target = {"brand": "NIKON", "model": "Z", "format": "HIF", "source": "manual"}
        image = {
            "file": "real.HEIF",
            "make": "NIKON CORPORATION",
            "model": "Z",
            "sha256": "digest",
            "errors": ["decode failed"],
        }
        actual, absent = matrix.models([image], [target, dict(target, model="ZR")])
        self.assertEqual((actual["photos"], actual["passed"], actual["missingTargets"]), (1, 0, ""))
        self.assertEqual((absent["photos"], absent["missingTargets"]), (0, "HIF"))
        self.assertIsNone(absent["first.thumbnail.p95.ms"])
        records = fetch.rows("targets.csv")
        self.assertEqual(
            len(records), len({(r["brand"], r["model"], r["format"]) for r in records})
        )
        self.assertTrue(all(r["source"].startswith("https://") for r in records))

    def test_direct_and_converted_tiff_targets_stay_distinct(self):
        targets = fetch.rows("targets.csv")
        self.assertTrue(
            all(r["output"] in {"capture", "camera TIFF", "in-camera conversion"} for r in targets)
        )
        gaps = {(g["model"], g["format"]): g for g in matrix.gaps([], targets)}
        self.assertEqual(gaps["NIKON D850", "TIF"]["output"], "capture")
        self.assertEqual(gaps["X-H2", "TIF"]["output"], "in-camera conversion")
        self.assertEqual(gaps["X-H2", "HIF"]["output"], "capture")

    def test_camera_format_matrix_keeps_orientations_and_readbacks_separate(self):
        image = {
            "file": "a.JPEG",
            "make": "Canon",
            "model": "R",
            "sha256": "digest",
            "orientation": 6,
            "ms": [{"full": 120}, {}],
            "full": [800, 1200],
            "errors": [],
        }
        heif = dict(image, file="b.HEIF", orientation=1, rotation=0, errors=["readback failed"])
        del heif["full"]
        targets = [
            {"brand": "CANON", "model": "R", "format": fmt, "source": "manual"}
            for fmt in ("HIF", "CR3")
        ]
        rows = list(matrix.models([image, heif], targets, by_format=True))
        self.assertEqual([r["family"] for r in rows], ["CR3", "HIF", "JPG"])
        missing, failed, jpeg = rows
        self.assertEqual(missing["missingTargets"], "CR3")
        self.assertEqual((failed["missingTargets"], failed["full.readbacks"]), ("", 0))
        self.assertEqual((failed["orientation"], failed["rotation"]), ("1", "0"))
        self.assertEqual((jpeg["orientation"], jpeg["rotation"]), ("6", ""))
        self.assertEqual((jpeg["full.readbacks"], jpeg["first.full.p95.ms"]), (1, 120))
        # A scrubbed HIF exercises the decoder but leaves the original outstanding.
        only = dict(heif, file="nikon_zr_hlg.hif")
        target = next(matrix.models([only], targets[:1], by_format=True))
        self.assertEqual((target["missingTargets"], target["compatibilityOnly"]), ("HIF", 1))
        self.assertEqual(list(matrix.gaps([heif], targets[:1])), [])
        gap = next(matrix.gaps([only], targets[:1]))
        self.assertEqual(
            (gap["source"], gap["format"], gap["compatibilityOnly"]), ("manual", "HIF", 1)
        )

    def test_bad_download_is_never_reused(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "test"
            path.write_bytes(b"truncated")
            with self.assertRaises(ValueError):
                fetch.verify(path, {"sha256": hashlib.sha256(b"complete").hexdigest()})
            failed = check.run_case(path, {"sha256": hashlib.sha256(b"complete").hexdigest()})
            self.assertNotIn("sha256", failed)
            self.assertIn("Checksum mismatch", failed["errors"][0])

    def test_metadata_units_and_missing_values(self):
        tags = {
            "Make": "SIGMA",
            "Model": "fp",
            "ISO": 200,
            "ExposureTime": "1/250",
            "FocalLength": 26.0,
            "FNumber": 2.8,
        }
        capture = {
            "cameraMake": "SIGMA",
            "cameraModel": "fp",
            "iso": "200",
            "exposureTime": "1/250 s",
            "focalLength": "26.0 mm",
            "aperture": "f/2.8",
        }
        self.assertEqual(check.metadata_errors(tags, capture), [])
        capture.update(cameraModel=None, iso="400", aperture="f/4")
        self.assertEqual(len(check.metadata_errors(tags, capture)), 3)

    def test_orientation_reference_rejects_transforms_and_channel_swaps(self):
        with tempfile.TemporaryDirectory() as tmp:
            samples = []
            for index, path in enumerate(check.controls(Path(tmp)), 1):
                _, size, reference = check.reference(path, {"Orientation": index})
                self.assertEqual(size, (960, 640) if index <= 4 else (640, 960))
                self.assertFalse(check.compare(size, size, reference, reference, 3)[0])
                red, green, blue = reference.split()
                swapped = Image.merge("RGB", (blue, green, red))
                for wrong in [swapped, ImageOps.mirror(reference), *samples]:
                    self.assertTrue(check.compare(size, size, wrong, reference, 3)[0])
                self.assertTrue(check.compare(size[::-1], size, reference, reference, 3)[0])
                samples.append(reference)
            self.assertEqual(len(samples), 8)

    def test_detail_transition_detects_all_direction_changes_and_ambiguous_scenes(self):
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp)
            chart = next(check.controls(directory))
            _, _, base = check.reference(chart, {"Orientation": 1})
            base.save(directory / "preview.png")
            for transform in Image.Transpose:
                base.transpose(transform).save(directory / "full.png")
                result = {"preview": [512, 512], "full": [4096, 4096], "errors": []}
                check.transition(result, directory)
                self.assertEqual(result["errors"], [f"preview to full likely {transform.name}"])
            for name in ("preview", "full"):
                Image.new("RGB", (32, 32), "#404040").save(directory / f"{name}.png")
            result = {"preview": [512, 256], "full": [4096, 4096], "errors": []}
            check.transition(result, directory)
            self.assertEqual(result["errors"], ["preview to full aspect changed"])

    def test_failed_stages_do_not_count_as_fast_reads(self):
        stats = check.summary(
            [
                {"ms": [{"preview": 210}, {"preview": 4}]},
                {"ms": [{"thumbnail": 10}, {}]},
                {"errors": ["missing"]},
            ]
        )
        self.assertEqual(stats["first.preview"]["count"], 1)
        self.assertEqual(stats["repeat.preview"]["p95"], 4)
        self.assertNotIn("repeat.thumbnail", stats)

    def test_matrix_keeps_failed_files_and_unavailable_timings(self):
        result = {"file": "=test.hif", "model": "M", "make": "A", "errors": ["decode failed"]}
        row = matrix.record(result)
        self.assertEqual(row["status"], "failed")
        self.assertEqual(row["file"], "'=test.hif")
        self.assertIsNone(row["first.preview.ms"])
        self.assertEqual(check.coverage([result])[0]["failures"], ["=test.hif"])

    def test_crop_reference_scales_edges_and_avoids_double_cropping(self):
        canon = {
            "ImageWidth": 6000,
            "ImageHeight": 4000,
            "CroppedImageWidth": 4000,
            "CroppedImageHeight": 4000,
            "CroppedImageLeft": 1000,
            "CroppedImageTop": 0,
        }
        self.assertEqual(check.frame_bounds(".CR3", canon, (3000, 2000)), (500, 0, 2500, 2000))
        self.assertIsNone(check.frame_bounds(".CR3", canon, (2000, 2000)))
        lumix = {
            "SensorTopBorder": 8,
            "SensorLeftBorder": 8,
            "SensorRightBorder": 4904,
            "SensorBottomBorder": 3680,
            "CropTop": 12,
            "CropLeft": 624,
            "CropRight": 4288,
            "CropBottom": 3676,
        }
        self.assertEqual(check.frame_bounds(".RW2", lumix, (1920, 1440)), (242, 2, 1678, 1438))
        with self.assertRaises(ValueError):
            check.frame_bounds(".RW2", dict(lumix, CropLeft=7), (1920, 1440))

    def test_capture_time_equivalence_keeps_subseconds_and_zone_significant(self):
        tags = {"Make": "SONY", "Model": "test", "DateTimeOriginal": "2023:03:18 19:03:38"}
        capture = {"cameraMake": "SONY", "cameraModel": "test", "capturedAt": "2023-03-18T19:03:38"}
        self.assertEqual(check.metadata_errors(tags, capture), [])
        for suffix in ("Z", "+08:00", ".200"):
            self.assertTrue(
                check.metadata_errors(
                    tags, dict(capture, capturedAt=capture["capturedAt"] + suffix)
                )
            )

    def test_inspector_prefers_xmp_timestamp_without_changing_pairing(self):
        clock = "2025:06:09 13:09:05"
        packet = {"XMP-exif:DateTimeOriginal": clock + "+01:00"}
        exif = {"Make": "SONY", "Model": "test", "DateTimeOriginal": clock, "XMP": "(Binary data)"}
        with mock.patch.object(
            check.subprocess, "check_output", side_effect=[json.dumps([exif]), json.dumps([packet])]
        ):
            tags = check.exif(Path("portrait.JPG"))
        self.assertEqual(tags["DateTimeOriginal"], clock)
        capture = {
            "cameraMake": "SONY",
            "cameraModel": "test",
            "capturedAt": "2025-06-09T13:09:05+01:00",
        }
        self.assertEqual(check.metadata_errors(tags, capture), [])
        for actual in (clock, clock + ".123+01:00", clock + "-01:00"):
            self.assertTrue(check.metadata_errors(tags, dict(capture, capturedAt=actual)))

    def test_camera_crop_is_independent_of_the_embedded_jpeg(self):
        frame = {"file": "3382.CR3", "preview": [4096, 2731], "errors": []}
        check.check_crop(frame, {"CroppedImageWidth": 4000, "CroppedImageHeight": 4000})
        self.assertIn("camera crop 4000x4000", frame["errors"][0])
        portrait = {"file": "frame.NEF", "thumbnail": [288, 512], "errors": []}
        check.check_crop(portrait, {"CropHiSpeed": "9 5600 3728 5600 3144 0 292", "Orientation": 6})
        self.assertEqual(portrait["cameraCrop"], [3144, 5600])
        self.assertFalse(portrait["errors"])
        sony = {"file": "4915.ARW", "preview": [1080, 1920], "full": [3708, 4928], "errors": []}
        check.check_crop(
            sony,
            {"FullImageSize": "4896 2752", "DefaultCropSize": "4896 3672", "Orientation": 6},
        )
        self.assertEqual(sony["cameraCrop"], [2752, 4896])
        self.assertEqual(sony["errors"], ["full 3708x4928 vs camera crop 2752x4896"])
        g9 = {"file": "2585.RW2", "preview": [1920, 1440], "full": [5280, 3904], "errors": []}
        check.check_crop(g9, {"PanasonicImageWidth": 5184, "PanasonicImageHeight": 3888})
        self.assertEqual(g9["errors"], ["full 5280x3904 vs camera crop 5184x3888"])

    def test_nef_medium_size_uses_the_recorded_frame_with_an_independent_mode_check(self):
        tags = {
            "CropHiSpeed": "11 8288 5520 8288 5520 0 0",
            "CropArea": "15 5 7074 4716",
            "Orientation": 8,
        }
        frame = {"file": "image.NEF", "full": [4716, 7074], "errors": []}
        check.check_crop(frame, tags)
        self.assertEqual(frame["cameraCrop"], [4716, 7074])
        self.assertEqual(frame["nativeSize"], [4716, 7074])
        self.assertFalse(frame["errors"])
        padded = dict(frame, full=[4728, 7104], errors=[])
        check.check_crop(padded, tags)
        self.assertEqual(padded["errors"], ["full size [4728, 7104] vs native [4716, 7074]"])
        check.check_crop(frame, dict(tags, CropHiSpeed="9 5600 3728 5600 3144 0 292"))
        self.assertEqual(frame["errors"], ["NEF CropArea conflicts with CropHiSpeed"])
        for area in ("15 5 7074", "15 5 7074 0", "-1 5 7074 4716"):
            invalid = {"file": "image.NEF", "errors": []}
            check.check_crop(invalid, dict(tags, CropArea=area))
            self.assertEqual(invalid["errors"], ["invalid NEF CropArea"])

    def test_rw2_selected_crop_precedes_full_sensor_and_respects_orientation(self):
        tags = {
            "PanasonicImageWidth": 4896,
            "PanasonicImageHeight": 3672,
            "CropLeft": 8,
            "CropTop": 468,
            "CropRight": 4904,
            "CropBottom": 3220,
            "Orientation": 8,
        }
        result = {"file": "2712.RW2", "preview": [1440, 1920], "errors": []}
        check.check_crop(result, tags)
        self.assertEqual(result["cameraCrop"], [2752, 4896])
        self.assertEqual(result["errors"], ["preview 1440x1920 vs camera crop 2752x4896"])
        square = {"file": "2713.RW2", "thumbnail": [256, 256], "errors": []}
        check.check_crop(
            square, dict(tags, CropLeft=624, CropTop=12, CropRight=4288, CropBottom=3676)
        )
        self.assertEqual(square["cameraCrop"], [3664, 3664])
        self.assertEqual(square["errors"], [])
        check.check_crop(square, dict(tags, CropBottom=468))
        self.assertEqual(square["errors"], ["invalid RW2 crop bounds"])


if __name__ == "__main__":
    unittest.main()
