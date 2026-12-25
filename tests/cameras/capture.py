"""Compare consecutive inspector reads with grouped EXIF, MakerNote and XMP tags."""

import argparse
import csv
import json
import math
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

import check
import fetch
import latency
import matrix
from repetitions import complete

EXTRA_TAGS = (
    "ExposureCompensation",
    "LensMake",
    "LensModel",
    "Lens",
    "Temperature",
    "Tint",
    "WBShiftGM",
    "ColorTemperature",
    "ColorCompensationFilter",
    "AutoLightingOptimizer",
    "DynamicRangeOptimizer",
    "ReleaseMode",
    "SequenceNumber",
    "YCbCrSubSampling",
    "ChromaFormat",
)
CHROMA = {
    "1 1": "4:4:4",
    "1 2": "4:4:0",
    "2 1": "4:2:2",
    "2 2": "4:2:0",
    "4 1": "4:1:1",
    "4 2": "4:1:0",
}
SONY_DRIVE = {
    0: "Normal",
    2: "Continuous",
    5: "Exposure Bracketing",
    6: "White Balance Bracketing",
    8: "DRO Bracketing",
}
SONY_DRO = {
    0: "Off",
    1: "Standard",
    2: "Advanced Auto",
    3: "Auto",
    **{8 + i: f"Advanced Lv{i + 1}" for i in range(5)},
    **{16 + i: f"Lv{i + 1}" for i in range(5)},
}


def text(tags, *names):
    for name in names:
        if name in tags and (value := str(tags[name]).strip()):
            return value
    return None


def tint(value, positive):
    if not value:
        return "0"
    negative = "G" if positive == "M" else "M"
    return f"{value:+d} ({positive if value > 0 else negative})"


def extra_fields(tags, suffix):
    # EXIF and XMP can contain different, independently valid lens names.
    fields = {
        "lensMake": text(tags, "XMP-exifEX:LensMake", "ExifIFD:LensMake"),
        "lensModel": text(tags, "XMP-exifEX:LensModel", "XMP-aux:Lens", "ExifIFD:LensModel"),
        "exposureCompensation": tags.get(
            "XMP-exif:ExposureCompensation", tags.get("ExifIFD:ExposureCompensation")
        ),
    }
    # File:YCbCrSubSampling in a RAW may describe a preview or a secondary IFD.
    if suffix in fetch.JPEG:
        fields["chromaSubsampling"] = CHROMA[tags["File:YCbCrSubSampling"]]
    elif suffix in fetch.HEIF:
        fields["chromaSubsampling"] = {0: "4:0:0", 1: "4:2:0", 2: "4:2:2", 3: "4:4:4"}[
            tags["QuickTime:ChromaFormat"]
        ]
    make = tags["IFD0:Make"].upper()
    if make == "SONY":
        kelvin = tags.get("Sony:ColorTemperature")
        if kelvin not in (None, 65535, 4294967295):
            fields["colorTemperature"] = f"{kelvin} K" if kelvin else "Auto"
        if "Sony:ColorCompensationFilter" in tags:
            fields["tint"] = tint(tags["Sony:ColorCompensationFilter"], "M")
        if "Sony:DynamicRangeOptimizer" in tags:
            fields["dynamicRangeOptimizer"] = SONY_DRO[tags["Sony:DynamicRangeOptimizer"]]
        if "Sony:ReleaseMode" in tags:
            fields["releaseMode"] = SONY_DRIVE[tags["Sony:ReleaseMode"]]
        if "Sony:SequenceNumber" in tags:
            number = tags["Sony:SequenceNumber"]
            fields["sequenceNumber"] = None if number in (0, 65535, 4294967295) else number
    elif make == "CANON":
        if tags.get("Canon:ColorTemperature", 0) > 0:
            fields["colorTemperature"] = f"{tags['Canon:ColorTemperature']} K"
        if "Canon:WBShiftGM" in tags:
            fields["tint"] = tint(tags["Canon:WBShiftGM"], "G")
        if "Canon:AutoLightingOptimizer" in tags:
            fields["dynamicRangeOptimizer"] = {0: "Standard", 1: "Low", 2: "Strong", 3: "Off"}[
                tags["Canon:AutoLightingOptimizer"]
            ]
    kelvin = tags.get("XMP-crs:Temperature", tags.get("XMP-crs:ColorTemperature"))
    if kelvin is not None and int(kelvin) > 0:
        fields["colorTemperature"] = f"{int(kelvin)} K"
    if "XMP-crs:Tint" in tags:
        fields["tint"] = str(int(tags["XMP-crs:Tint"]))
    return fields


def matches(field, expected, actual):
    if field == "exposureCompensation" and expected is not None:
        # The inspector rounds a rational number of stops to two decimal places.
        if not isinstance(actual, str) or not re.fullmatch(r"[+-]?\d+(?:\.\d+)? EV", actual):
            return False
        return math.isclose(float(actual[:-3]), float(expected), rel_tol=0, abs_tol=0.005000001)
    return type(actual) is type(expected) and actual == expected


def compare(tags, name, capture):
    base = {k: tags.get("ExifIFD:" + k, tags.get("IFD0:" + k)) for k in check.FIELDS}
    if "XMP-exif:DateTimeOriginal" in tags:
        base["DateTimeOriginal"] = tags["XMP-exif:DateTimeOriginal"]
    errors = check.metadata_errors(base, capture)
    expected = {key: base[tag] for tag, key in check.FIELDS.items()}
    extra = extra_fields(tags, Path(name).suffix.upper())
    expected.update(extra)
    for key, value in expected.items():
        if key not in capture:
            errors.append(f"{key} missing from inspector")
        elif (key in extra or value is None) and not matches(key, value, capture[key]):
            errors.append(f"{key}: {capture[key]!r} vs {value!r}")
    return expected, errors


def ordered(records, field, paths):
    if not isinstance(records, list) or not all(isinstance(row, dict) for row in records):
        raise ValueError(f"Invalid {field} batch")
    if len(set(paths)) != len(paths) or [row.get(field) for row in records] != [
        str(p) for p in paths
    ]:
        raise ValueError(f"Missing, duplicate or reordered {field} in batch")
    return records


def reference(paths):
    args = ["-" + k + ("" if k == "ExposureTime" else "#") for k in (*check.FIELDS, *EXTRA_TAGS)]
    data = subprocess.check_output(
        ["exiftool", "-j", "-G1", "-a", "-q", "-q", *args, *paths], timeout=120
    )
    return ordered(json.loads(data), "SourceFile", paths)


def probe(paths):
    data = subprocess.check_output([check.BINARY, "--camera-metadata", *paths], timeout=120)
    records = ordered(json.loads(data.splitlines()[-1]), "path", paths)
    for path, record in zip(paths, records, strict=True):
        if not isinstance(record.get("capture"), dict):
            raise TypeError(f"{path.name}: missing inspector response {record.get('errors')}")
    return records


def measurements(results):
    for row in results:
        attempts = row["ms"]
        if len(attempts) != 2:
            raise ValueError(f"{row['file']}: incomplete attempt count")
        for prefix, attempt in zip(("first", "repeat"), attempts, strict=True):
            yield prefix + ".metadata", row["file"], attempt.get("metadata")


def run(scope):
    entries = fetch.select(scope)
    catalog = {fetch.filename(r).name: r for r in entries}
    if len(catalog) != len(entries) or len({r["sha256"] for r in entries}) != len(entries):
        raise ValueError("Duplicate name or hash in the camera manifest")
    build = check.binary_digest()
    results = []
    populated = Counter()
    for start in range(0, len(entries), 128):
        batch = entries[start : start + 128]
        paths = [fetch.filename(row).resolve(strict=True) for row in batch]
        for path, row in zip(paths, batch, strict=True):
            fetch.verify(path, row)
        tags = reference(paths)
        measured = probe(paths)
        for row, path, info, result in zip(batch, paths, tags, measured, strict=True):
            expected, errors = compare(info, path.name, result["capture"])
            populated.update(k for k, v in expected.items() if v is not None)
            result["errors"].extend(errors)
            result.update(file=path.name, sha256=row["sha256"], expected=expected)
            del result["path"]
            results.append(result)
    if build != check.binary_digest():
        raise ValueError("The release binary changed during the metadata run")
    report = {
        "binarySha256": build,
        "scope": scope,
        "missing": [],
        "results": results,
        "fieldsWithValue": populated,
        "latency": list(latency.summarize(measurements(results))),
    }
    complete(report, catalog)
    return report


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--scope", choices=fetch.SCOPES, default="smoke")
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    try:
        report = run(args.scope)
    except (
        OSError,
        KeyError,
        ValueError,
        TypeError,
        IndexError,
        subprocess.SubprocessError,
    ) as error:
        parser.error(str(error))
    target = args.report or fetch.ROOT / f"{args.scope}-metadata.json"
    target.parent.mkdir(parents=True, exist_ok=True)
    target.write_text(json.dumps(report, indent=2) + "\n")
    writer = csv.DictWriter(
        sys.stdout,
        fieldnames=["file", "fieldsWithValue", "firstMs", "repeatMs", "errors", "sha256"],
        lineterminator="\n",
    )
    writer.writeheader()
    for r in report["results"]:
        writer.writerow(
            matrix.safe_row(
                {
                    "file": r["file"],
                    "fieldsWithValue": sum(v is not None for v in r["expected"].values()),
                    "firstMs": r["ms"][0]["metadata"],
                    "repeatMs": r["ms"][1]["metadata"],
                    "errors": " | ".join(r["errors"]),
                    "sha256": r["sha256"],
                }
            )
        )
    failed = sum(bool(r["errors"]) for r in report["results"])
    print(f"{len(report['results'])} checked, {failed} failed. {target}", file=sys.stderr)
    return int(failed > 0)


if __name__ == "__main__":
    raise SystemExit(main())
