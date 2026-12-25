"""Audit 1:1 same-file reference coverage separately from camera rendering differences."""

import argparse
import csv
import json
import math
import re
import sys
from pathlib import Path

import check
import fetch
import libraw_detail
import matrix
import native_detail


def reference(case):
    """Select by delivered representation. A paired photo cannot verify the delivered pixels."""
    name = case["file"]
    if check.delivered_sensor(case):
        if name in libraw_detail.GRIDS:
            return (
                case.get("librawReference"),
                case.get("metalLibrawMAE"),
                case.get("librawLumaEdge"),
            )
        return (
            case.get("systemMetalReference"),
            case.get("systemMetalMAE"),
            case.get("systemMetalLumaEdge"),
        )
    if case.get("metalComparison", "").startswith("paired "):
        if not check.delivered_embedded(case):
            return None, None, None
        return (
            case.get("sourceMetalComparison"),
            case.get("sourceMetalMAE"),
            case.get("sourceLumaEdge"),
        )
    return case.get("metalComparison"), case.get("metalMAE"), case.get("referenceLumaEdge")


def valid(value):
    return type(value) in (int, float) and math.isfinite(value) and 0 <= value <= 255


def check_sensor_crop(case):
    """Verify a native grid and direction, allowing the recorded active area to be inset."""
    name = case["file"]
    libraw = name in libraw_detail.GRIDS
    grid = case.get("librawGrid" if libraw else "systemMetalGrid")
    box = case.get("librawMetalBox" if libraw else "systemMetalBox")
    if not (
        isinstance(grid, list)
        and len(grid) == (4 if libraw else 2)
        and isinstance(box, list)
        and len(box) == 4
        and all(type(n) is int and n >= 0 for n in grid + box)
    ):
        raise ValueError(f"{name}: invalid sensor reference grid")
    orientation = case.get("orientation")
    if orientation is None:
        orientation = 1
    full, region = case["full"], case["metalRegion"]
    if libraw:
        bounds = case.get("librawCrop")
        if tuple(grid) != libraw_detail.GRIDS[name] or orientation != 1 or not bounds:
            raise ValueError(f"{name}: unexpected LibRaw grid")
        expected = native_detail.stored_box(grid[:2], full, region, orientation, bounds)
        if expected != tuple(box):
            raise ValueError(f"{name}: incorrect LibRaw crop")
    else:
        # Older system reports have the uncropped size but no explicit crop origin.
        size = full[::-1] if orientation in (5, 6, 7, 8) else full
        local = native_detail.stored_box(size, full, region, orientation)
        dx, dy = box[0] - local[0], box[1] - local[1]
        if not (
            0 <= dx <= grid[0] - size[0]
            and 0 <= dy <= grid[1] - size[1]
            and box[2:] == [local[2] + dx, local[3] + dy]
        ):
            raise ValueError(f"{name}: inconsistent system crop")


def verdict(case):
    name = case["file"]
    label, mae, edges = reference(case)
    area = case.get("metalRegion")
    size = case.get("full")
    if not (
        label
        and isinstance(mae, list)
        and len(mae) == 3
        and all(map(valid, mae))
        and isinstance(area, list)
        and len(area) == 4
        and isinstance(size, list)
        and len(size) == 2
        and all(type(x) is int and x >= 0 for x in area + size)
        and 0 < area[2] <= 512
        and 0 < area[3] <= 384
        and area[0] + area[2] <= size[0]
        and area[1] + area[3] <= size[1]
    ):
        raise ValueError(f"{name}: missing native comparison or invalid grid")
    if check.delivered_embedded(case):
        expected = "embedded PQ grid" if name in check.HDR else "embedded JPEG"
        if label != expected:
            raise ValueError(f"{name}: expected {expected}")
    elif check.delivered_sensor(case):
        check_sensor_crop(case)
        if name in libraw_detail.GRIDS:
            if not label.startswith("rawpy "):
                raise ValueError(f"{name}: missing native LibRaw crop")
        elif label != "ColorSync RAW (sRGB)":
            raise ValueError(f"{name}: missing native system crop")
    else:
        suffix = Path(name).suffix.upper()
        if suffix in fetch.JPEG:
            kind = "JPEG"
        elif suffix in fetch.HEIF:
            kind = "HEIF"
        elif suffix in fetch.TIFF:
            kind = "TIFF"
        elif suffix == ".HSP":
            kind = "HSP"
        else:
            raise ValueError(f"{name}: unknown delivery")
        if label != f"primary {kind}":
            raise ValueError(f"{name}: missing primary {kind} reference")
    actual = case.get("metalLumaEdge")
    if not valid(actual) or not valid(edges):
        raise ValueError(f"{name}: missing luma detail comparison")
    passed = max(mae) <= 3 and not native_detail.lost_detail(actual, edges)
    return matrix.safe_row(
        {
            "file": name,
            "reference": label,
            "region": " ".join(map(str, area)),
            "maxChannelMAE": round(max(mae), 6),
            "referenceLumaEdge": round(edges, 6),
            "metalLumaEdge": round(actual, 6),
            "edgeRatio": round(actual / edges, 6) if edges >= 0.5 else "",
            "patchStatus": "passed" if passed else "failed",
            "cameraErrors": " | ".join(case["errors"]),
            "report": case["report"],
            "sha256": case["sha256"],
        }
    )


def verified_cases(paths):
    builds = {json.loads(path.read_text()).get("binarySha256") for path in paths}
    if len(builds) != 1 or not re.fullmatch("[a-f0-9]{64}", builds.pop() or ""):
        raise ValueError("The base and all rechecks must identify one build")
    cases = matrix.rechecked(paths)
    catalog = {fetch.filename(r).name: r["sha256"] for r in fetch.select("all")}
    if {r["file"]: r["sha256"] for r in cases} != catalog:
        raise ValueError("A full run with exact fixture hashes is required")
    return cases


def audit(paths):
    return [verdict(r) for r in verified_cases(paths)]


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "reports", type=Path, nargs="+", help="Full run followed by ordered rechecks"
    )
    args = parser.parse_args()
    try:
        records = audit(args.reports)
    except (OSError, ValueError, KeyError, TypeError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, fieldnames=list(records[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(records)
    failed = sum(r["patchStatus"] == "failed" for r in records)
    print(f"{len(records)} native references, {failed} patch failures", file=sys.stderr)
    return int(failed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
