"""Report inputs must cover the same files, build and metadata observations."""

import unittest
from unittest import mock

import report


class CameraReport(unittest.TestCase):
    def test_require_one_release_and_manifest_for_both_runs(self):
        photo = {
            "file": "a.JPG",
            "sha256": "b" * 64,
            "capture": {"iso": "100"},
            "expected": {"iso": 100},
        }
        full = {"binarySha256": "a" * 64, "results": [photo], "missing": []}
        metadata = full | {"scope": "all"}
        catalog = {photo["file"]: photo}
        self.assertEqual(report.verified_reads(full, metadata, catalog), catalog)
        for patch in [
            {"scope": "public"},
            {"binarySha256": "b" * 64},
            {"results": []},
            {"results": [photo, photo]},
            {"results": [photo | {"sha256": "c" * 64}]},
            {"results": [photo | {"expected": {}}]},
        ]:
            with self.assertRaises(ValueError):
                report.verified_reads(full, metadata | patch, catalog)

    def test_recheck_requires_same_binary_scope_and_photo_hashes(self):
        build = "a" * 64
        photo = {
            "file": "a.HIF",
            "sha256": "b" * 64,
            "errors": [],
            "ms": [{"metadata": 1, "thumbnail": 2, "preview": 3}] * 2,
        }
        data = {"binarySha256": build, "missing": [], "results": [photo]}
        with (
            mock.patch("fetch.select", side_effect=lambda s: [photo] if s == "heif" else []),
            mock.patch("fetch.filename", return_value=report.Path(photo["file"])),
        ):
            measured = report.service_recheck(data, build)
            self.assertEqual(measured["scope"], "heif")
            self.assertEqual(len(measured["stages"]), 6)
            for patch in [
                {"binarySha256": "c" * 64},
                {"results": [photo | {"file": "other.HIF"}]},
                {"results": [photo | {"sha256": "e" * 64}]},
                {"results": [photo, photo]},
            ]:
                with self.assertRaises(ValueError):
                    report.service_recheck(data | patch, build)

    def test_metadata_error_or_change_survives_good_pixels(self):
        case = {
            "file": "a.JPG",
            "sha256": "a" * 64,
            "make": "SONY",
            "model": "test",
            "capture": {"iso": "100"},
            "ms": [{}, {}],
            "delivery": ["delivery=artifact kind=Original origin=Some(PrimaryImage)"],
            "transition": {"identityMAE": 0.3},
            "preview": [8, 6],
            "thumbnail": [4, 3],
            "thumbnailMAE": [1, 2, 3],
            "previewMAE": [1, 1, 1],
            "reference": "primary",
            "fullMAE": [0, 0, 0],
            "metalMAE": [0, 0, 0],
            "errors": [],
        }
        read = {
            "ms": [{"metadata": 1}, {"metadata": 0.02}],
            "errors": ["wrong ISO"],
            "expected": {"iso": 100},
            "capture": {"iso": "200"},
        }
        patch = {
            "region": "0 0 4 3",
            "reference": "primary JPEG",
            "patchStatus": "passed",
            "maxChannelMAE": 0,
            "edgeRatio": 1,
        }
        row = report.photo(case, read, patch, "archive/a.JPG")
        self.assertFalse(row["errors"])
        self.assertFalse(row["patchFailed"])
        self.assertEqual(len(row["metadataErrors"]), 2)
        self.assertEqual(row["source"], "")

    def test_html_escapes_metadata_and_only_links_web_sources(self):
        script = "</script><img src=x onerror=alert(1)>"
        self.assertNotIn(script, report.render({"model": script}))
        self.assertEqual(
            report.source_link("https://example.org/a | more"), "https://example.org/a"
        )
        for source in ("javascript:alert(1)", "file:///tmp/test", "archive/x", ""):
            self.assertEqual(report.source_link(source), "")
