"""Check renderer fidelity independently of camera and HDR rendition differences."""

import argparse
import csv
import sys
from pathlib import Path

import check
import evidence
import libraw_detail
import matrix
import native_detail


def peak(case, key):
    values = case.get(key)
    if not isinstance(values, list) or len(values) != 3 or not all(map(evidence.valid, values)):
        raise ValueError(f"{case['file']}: missing or invalid {key}")
    return max(values)


def system_reference(case, hsp):
    """Require the configured sRGB conversion for both the frame and the GPU crop."""
    if hsp:
        frame = {"HSP HEVC via ColorSync sRGB"}
        region = "ColorSync HSP (sRGB)"
        orientation = case["orientation"]
        size = case["systemMetalGrid"]
        expected = native_detail.stored_box(size, case["full"], case["metalRegion"], orientation)
        if (
            case["systemSize"] != case["full"]
            or expected is None
            or tuple(case["systemMetalBox"]) != expected
        ):
            raise ValueError(f"{case['file']}: invalid HSP grid")
    else:
        frame = {"ColorSync sRGB", "ColorSync sRGB (camera crop)"}
        region = "ColorSync RAW (sRGB)"
    if case.get("fullSystemReference") not in frame or case.get("systemMetalReference") != region:
        raise ValueError(f"{case['file']}: missing system reference")
    return region, peak(case, "fullSystemMAE"), peak(case, "systemMetalMAE")


def evaluate(case, patch):
    """Require positive evidence even if the earlier probe recorded no errors."""
    name = case["file"]
    sensor = check.delivered_sensor(case)
    hsp = Path(name).suffix.upper() == ".HSP"
    if sensor != (check.ACTIVE_SOURCE.get(name) == "sensor"):
        raise ValueError(f"{name}: unexpected RAW delivery")
    if not case.get("delivery") or not case.get("transition"):
        raise ValueError(f"{name}: missing delivery or preview transition")
    frame = peak(case, "fullMAE")
    differences = set()
    errors = []
    for stage, limit in (("thumbnail", 8), ("preview", 3)):
        if not case.get(stage) or peak(case, stage + "MAE") > limit:
            errors.append(f"invalid {stage} delivery")
    if (sensor or hsp) and frame > 3:
        differences.add(f"full RGB MAE {frame:.2f} > 3")
    if hsp:
        original = peak(case, "metalMAE")
        if original > 3:
            differences.add(f"native HSP RGB MAE {original:.2f} > 3")
        if native_detail.lost_detail(case["metalLumaEdge"], case["referenceLumaEdge"]):
            errors.append("lost HSP detail relative to FFmpeg")
    if sensor:
        libraw = name in libraw_detail.GRIDS
        backend = "LibRawDevelopment" if libraw else "AppleCoreImage"
        if not any(s.startswith(f'full_backend=Some("{backend}")') for s in case["delivery"]):
            raise ValueError(f"{name}: unverified RAW developer")
    if name in libraw_detail.GRIDS:
        label = patch["reference"]
        frame_label = label
        frame, region = peak(case, "fullLibrawMAE"), peak(case, "metalLibrawMAE")
    elif sensor or hsp:
        label, frame, region = system_reference(case, hsp)
        frame_label = case["fullSystemReference"]
        errors.extend(case["systemDifferences"] + case["systemMetalDifferences"])
        detail = case["systemMetalLumaEdge"]
        if not evidence.valid(detail) or native_detail.lost_detail(case["metalLumaEdge"], detail):
            errors.append("invalid system detail")
    else:
        label = patch["reference"]
        frame_label = case["reference"]
        region = max(evidence.reference(case)[1])
    if not hsp and patch["patchStatus"] != "passed":
        errors.append("same-file patch failed")
    if frame > 3 or region > 3:
        errors.append("renderer RGB MAE exceeds 3")
    errors.extend(e for e in case["errors"] if e not in differences)
    return matrix.safe_row(
        {
            "file": name,
            "status": "failed" if errors else "passed",
            "reference": label,
            "frameReference": frame_label,
            "frameMAE": round(frame, 6),
            "regionMAE": round(region, 6),
            "errors": " | ".join(errors),
            "renditionDifferences": " | ".join(sorted(differences)),
            "originalErrors": " | ".join(case["errors"]),
            "sha256": case["sha256"],
        }
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    args = parser.parse_args()
    try:
        cases = evidence.verified_cases([args.report])
        records = [evaluate(case, evidence.verdict(case)) for case in cases]
    except (KeyError, TypeError, ValueError, OSError) as error:
        parser.error(str(error))
    writer = csv.DictWriter(sys.stdout, fieldnames=records[0], lineterminator="\n")
    writer.writeheader()
    writer.writerows(records)
    failed = sum(r["status"] == "failed" for r in records)
    different = sum(bool(r["renditionDifferences"]) for r in records)
    print(
        f"{len(records)} files, {failed} rendering failures, "
        f"{different} camera/FFmpeg rendition differences",
        file=sys.stderr,
    )
    return int(failed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
