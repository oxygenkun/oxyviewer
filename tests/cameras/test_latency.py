"""Offline checks for the camera performance gate."""

import unittest

import latency


class CameraLatency(unittest.TestCase):
    def test_small_format_regression_can_hide_in_the_mixed_p95(self):
        ms = {"metadata": 1, "thumbnail": 10, "preview": 40, "full": 100}
        repeat = {"metadata": 0.1, "thumbnail": 1, "preview": 5}
        rows = [{"file": f"{i}.jpg", "ms": [ms, repeat]} for i in range(80)]
        rows += [
            {
                "file": f"{i}.{'HIF' if i % 2 else 'heif'}",
                "ms": [ms | {"preview": 601 if i < 2 else 40}, repeat],
            }
            for i in range(20)
        ]
        stats = {r["stage"]: r for r in latency.summarize(latency.samples(rows, {}))}
        self.assertEqual(stats["first.preview"]["status"], "pass")
        self.assertEqual(stats["jpeg.first.preview"]["count"], 80)
        self.assertEqual(stats["heif.first.preview"]["status"], "fail")
        self.assertEqual(stats["heif.first.preview"]["count"], 20)

    def test_format_only_reports_require_both_attempts_and_exclude_mixed_limits(self):
        first = {"metadata": 9, "thumbnail": 203, "preview": 450}
        repeat = {"metadata": 0.1, "thumbnail": 1, "preview": 5}
        row = {"file": "a.JPEG", "ms": [first, repeat]}
        stages = {stage for stage, _, _ in latency.samples([row], {}, "jpeg")}
        self.assertEqual(
            stages, {f"jpeg.first.{k}" for k in first} | {f"repeat.{k}" for k in repeat}
        )
        for scope, attempts in [("heif", row["ms"]), ("jpeg", [first, {}]), (None, row["ms"])]:
            with self.assertRaises(ValueError):
                list(latency.summarize(latency.samples([row | {"ms": attempts}], {}, scope)))

    def test_batches_require_one_build_and_one_measurement_per_photo(self):
        ms = {"metadata": 1, "thumbnail": 3, "preview": 9}
        photo = {"file": "a.JPG", "sha256": "a", "ms": [ms | {"full": 50}, ms]}
        other = photo | {"file": "b.JPG", "sha256": "b"}
        batch = {"binarySha256": "c" * 64, "missing": [], "results": [photo]}
        second = batch | {"results": [other, {"file": "orientation-3.jpg"}]}
        catalog = {r["file"]: r for r in (photo, other)}

        def evaluate(*reports):
            return latency.evaluate(latency.merge(reports), catalog, {})

        self.assertEqual(evaluate(batch, second)[0]["count"], 2)
        for invalid in (
            second | {"binarySha256": "d" * 64},
            second | {"missing": ["a.JPG"]},
            second | {"results": [other, photo]},
            second | {"results": [other, {"file": "a.JPG"}]},
        ):
            with self.assertRaises(ValueError):
                evaluate(batch, invalid)
        duplicate = other | {"sha256": "a"}
        catalog["b.JPG"] = duplicate
        with self.assertRaises(ValueError):
            evaluate(batch, second | {"results": [duplicate]})

    def test_percentiles_include_errors_and_use_nearest_rank(self):
        ms = {"thumbnail": 42, "preview": 45, "metadata": 2}
        slow = {"thumbnail": 400, "preview": 46, "metadata": 3}
        rows = [
            {
                "file": f"{i}.NEF",
                "errors": ["color"] if i >= 19 else [],
                "ms": [(slow if i >= 19 else ms) | {"full": 750}, ms],
            }
            for i in range(20)
        ]

        def stats():
            return {r["stage"]: r for r in latency.summarize(latency.samples(rows, {}))}

        measured = stats()
        first = measured["first.thumbnail"]
        self.assertEqual((first["count"], first["p95Ms"], first["aboveLimit"]), (20, 42, 1))
        self.assertEqual(
            (first["p99Ms"], first["slowest"], first["status"]), (400, "19.NEF", "pass")
        )
        self.assertEqual(measured["raw.first.thumbnail"]["count"], 20)
        self.assertEqual(measured["repeat.thumbnail"]["status"], "fail")
        rows[18]["ms"][0]["thumbnail"] = 180.0000001
        self.assertEqual(stats()["first.thumbnail"]["status"], "fail")
        rows.pop()
        self.assertEqual(stats()["first.thumbnail"]["status"], "observe")

    def test_pages_are_separate_and_incomplete_timings_fail_closed(self):
        ms = {"metadata": 0.03, "thumbnail": 2, "preview": 3}
        row = {
            "file": "f.RAF",
            "sha256": "abc",
            "ms": [ms | {"full": 3600}, ms],
            "pages": 3,
            "pageMs": [180, 100, 230],
            "firstPageMs": 3200,
        }
        report = {"binarySha256": "a" * 64, "missing": [], "results": [row]}
        catalog = {"f.RAF": {"sha256": "abc"}}

        def measure(data):
            return {
                r["stage"]: r for r in latency.evaluate(data, catalog, {"f.RAF": (11000, 4000)})
            }

        result = measure(report)
        self.assertNotIn("single.full", result)
        self.assertEqual(result["paged.first"]["p95Ms"], 3200)
        self.assertEqual(result["paged.scan"]["p95Ms"], 3600)
        self.assertEqual(result["paged.region"]["count"], 2)
        self.assertEqual(result["paged.region"]["slowest"], "f.RAF#3")
        for patch in ({"binarySha256": ""}, {"missing": ["unknown"]}, {"results": [row, row]}):
            with self.assertRaises(ValueError):
                measure(report | patch)
        for patch in (
            {"sha256": "xyz"},
            {"pageMs": []},
            {"pageMs": [1, 2, float("nan")]},
            {"ms": [ms, {}]},
            {"ms": [ms, ms]},
            {"pages": 2},
        ):
            with self.assertRaises(ValueError):
                measure(report | {"results": [row | patch]})
