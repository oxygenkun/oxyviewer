"""Check local-SSD P95 budgets on a complete pinned camera run, including color failures."""

import argparse
import csv
import json
import math
import re
import sys
from collections import defaultdict
from pathlib import Path

import fetch
from matrix import safe_row
from repetitions import complete

# Milliseconds. Use the unrounded measurement for the decision.
LIMITS = {
    "first.metadata": 8,
    "first.thumbnail": 180,
    "first.preview": 450,
    "repeat.metadata": 1,
    "repeat.thumbnail": 4,
    "repeat.preview": 10,
    "raw.first.metadata": 6,
    "raw.first.thumbnail": 65,
    "raw.first.preview": 300,
    "jpeg.first.metadata": 12,
    "jpeg.first.thumbnail": 250,
    "jpeg.first.preview": 500,
    "heif.first.metadata": 6,
    "heif.first.thumbnail": 200,
    "heif.first.preview": 600,
    "single.full": 1500,
    "paged.first": 4500,
    "paged.scan": 7000,
    "paged.region": 500,
}
FORMATS = {"raw": {".ARW", ".NEF", ".RW2", ".RAF"}, "jpeg": fetch.JPEG, "heif": fetch.HEIF}
SERVICE_SCOPES = ("jpeg", "heif")


def samples(results, large, service_scope=None):
    """Each photo contributes once per stage. Subsequent regions use their own distribution."""
    for row in results:
        name = row["file"]
        suffix = Path(name).suffix.upper()
        group = next((k for k, extensions in FORMATS.items() if suffix in extensions), None)
        if service_scope and group != service_scope:
            raise ValueError(f"{name}: expected a {service_scope} file")
        attempts = row.get("ms", [])
        if len(attempts) != 2:
            raise ValueError(f"{name}: need first and repeat timings")
        for label, attempt in zip(("first", "repeat"), attempts, strict=True):
            for stage in ("metadata", "thumbnail", "preview"):
                key = f"{label}.{stage}"
                if not service_scope or label == "repeat":
                    yield key, name, attempt.get(stage)
                if label == "first" and group:
                    yield f"{group}.{key}", name, attempt.get(stage)
        if service_scope:
            continue
        if name in large:
            w, h = large[name]
            pages = math.ceil(w / 4096) * math.ceil(h / 4096)
            if row.get("pages") != pages or len(row.get("pageMs", [])) != pages:
                raise ValueError(f"{name}: need timings for all {pages} regions")
            yield "paged.first", name, row.get("firstPageMs")
            yield "paged.scan", name, attempts[0].get("full")
            for i, ms in enumerate(row["pageMs"]):
                if i:
                    yield "paged.region", f"{name}#{i + 1}", ms
                elif not valid(ms):
                    raise ValueError(f"{name}: invalid first region timing")
        elif row.get("pages"):
            raise ValueError(f"{name}: unexpected paged delivery")
        else:
            yield "single.full", name, attempts[0].get("full")


def valid(ms):
    return type(ms) in (int, float) and math.isfinite(ms) and ms > 0


def summarize(measurements):
    groups = defaultdict(list)
    for stage, name, ms in measurements:
        if not valid(ms):
            raise ValueError(f"{name}: missing or invalid {stage}")
        groups[stage].append((ms, name))
    for stage, limit in LIMITS.items():
        times = sorted(groups[stage])
        n = len(times)
        if not n:
            continue
        percentiles = {p: times[math.ceil(n * p / 100) - 1][0] for p in (50, 95, 99, 100)}
        yield safe_row(
            {
                "stage": stage,
                "count": n,
                "limitMs": limit,
                **{f"p{p}Ms": round(ms, 6) for p, ms in percentiles.items()},
                "aboveLimit": sum(ms > limit for ms, _ in times),
                "slowest": times[-1][1],
                "status": "observe" if n < 20 else "pass" if percentiles[95] <= limit else "fail",
            }
        )


def merge(reports):
    """Combine disjoint batches without allowing a recheck to replace a slow file."""
    result = {"binarySha256": None, "missing": [], "results": []}
    for report in reports:
        build = report["binarySha256"]
        if not build or result["binarySha256"] not in (None, build):
            raise ValueError("Every batch must identify the same release build")
        result["binarySha256"] = build
        result["missing"].extend(report["missing"])
        result["results"].extend(report["results"])
    return result


def evaluate(report, catalog, large, service_scope=None):
    if not re.fullmatch("[0-9a-f]{64}", report.get("binarySha256", "")):
        raise ValueError("Need a report from one identified release build")
    for row in report["results"]:
        if not row.get("sha256") and not re.fullmatch(r"orientation-[1-8]\.(jpg|tif)", row["file"]):
            raise ValueError(f"{row['file']}: unexpected unpinned result")
    cases = complete(report, catalog)
    if len({row["sha256"] for row in cases.values()}) != len(cases):
        raise ValueError("Expected a single observation per distinct fixture hash")
    for name, case in cases.items():
        if case["sha256"] != catalog[name]["sha256"]:
            raise ValueError(f"{name}: fixture changed")
    output = list(summarize(samples(cases.values(), large, service_scope)))
    # A stress set of only 96–177 MP images is not the mixed population
    # used to calibrate ordinary service times. Enforce paging there.
    if not service_scope and cases.keys() == large.keys():
        for row in output:
            if not row["stage"].startswith("paged."):
                row["status"] = "observe"
    return output


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", nargs="+", type=Path, help="One run or disjoint batches")
    parser.add_argument(
        "--scope",
        choices=("all", "public", "representative", "large", *SERVICE_SCOPES),
        default="all",
        help="jpeg and heif check first and repeat services only. Other scopes require --full.",
    )
    parser.add_argument("--enforce", action="store_true", help="Exit 1 for a missed P95 budget")
    args = parser.parse_args()
    catalog = {fetch.filename(r).name: r for r in fetch.select(args.scope)}
    large = {r["file"]: (int(r["width"]), int(r["height"])) for r in fetch.rows("large.csv")}
    try:
        report = merge(json.loads(path.read_text()) for path in args.reports)
        output = evaluate(
            report, catalog, large, args.scope if args.scope in SERVICE_SCOPES else None
        )
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, fieldnames=output[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(output)
    errors = sum(bool(r["errors"]) for r in report["results"])
    print(
        f"Release {report['binarySha256']}, {errors} cases with errors (see check.py)",
        file=sys.stderr,
    )
    return int(args.enforce and any(r["status"] == "fail" for r in output))


if __name__ == "__main__":
    raise SystemExit(main())
