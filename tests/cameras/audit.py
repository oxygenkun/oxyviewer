"""Audit all pinned camera files and exposure pairs without starting the viewer."""

import csv
import json
import re
import subprocess
import sys
from pathlib import Path

from check import FIELDS, verify_capture, verify_direction
from fetch import (
    COMPATIBILITY,
    DIRECTIONS,
    JPEG,
    LIMITATIONS,
    PAIRS,
    REGIONAL_PAIRS,
    TIFF,
    download_url,
    filename,
    regional_model,
    rows,
    select,
    verify,
)
from matrix import safe_row

HISTORY = ("Software", "XMPToolkit", "CreatorTool", "HistorySoftwareAgent", "HistoryChanged")
REGIONAL_FIELDS = (
    "Orientation",
    "Rotation",
    "File:ImageWidth",
    "File:ImageHeight",
    "EXIF:ExifImageWidth",
    "EXIF:ExifImageHeight",
    "EXIF:ColorSpace",
    "Quality",
    "RawFormat",
    "RawImageBitsPerPixel",
    "BitsPerSample",
    "Compression",
    "ColorComponents",
    "YCbCrSubSampling",
    "ProfileDescription",
    "BitDepth",
    "IFD0:CropLeft",
    "IFD0:CropTop",
    "IFD0:CropRight",
    "IFD0:CropBottom",
    "Canon:CroppedImageWidth",
    "Canon:CroppedImageHeight",
    "Canon:RecordMode",
    "Panasonic:ImageQuality",
)
EDITORS = re.compile(
    r"Adobe|Photoshop|Lightroom|Capture One|darktable|ExifTool|GIMP", re.IGNORECASE
)


def history(tags):
    changes = tags.get("HistoryChanged", [])
    if changes:
        entries = changes if isinstance(changes, list) else [changes]
        return "metadata history" if set(entries) == {"/metadata"} else "review changes"
    if any(EDITORS.search(str(tags.get(k, ""))) for k in HISTORY):
        return "review tool marker"
    return "no marker detected"


def verify_container(name, tags):
    """Do not count JPEG exports with a RAW filename as original RAW captures."""
    suffix = Path(name).suffix[1:].upper()
    kind = tags.get("FileType")
    expected = {"JPG": "JPEG", "TIF": "TIFF", "ARQ": "ARW"}.get(suffix, suffix)
    if suffix == "HSP":
        valid = kind == "TIFF" and tags.get("Compression") == 51176
    elif suffix == "DNG":
        valid = kind == "DNG" and bool(tags.get("DNGVersion"))
    elif suffix == "NEF" and kind == "NRW":
        # ExifTool 13.55 guesses NRW from an IFD0 JPEG thumbnail. Only
        # accept that ambiguity for high-efficiency compressed Nikon NEFs.
        valid = tags.get("Compression") == 34713 and tags.get("NEFCompression") in (13, 14)
    elif suffix in ("HEIC", "HEIF", "HIF"):
        valid = kind in ("HEIF", "HEIC")
    else:
        valid = kind == expected
    if not valid:
        raise ValueError(f"Unexpected container for {name}: {kind}")
    if kind == "JPEG":
        # Compare the stored raster before EXIF rotation. A resized download
        # may still carry all the camera tags from the original.
        for axis in ("Width", "Height"):
            actual = tags.get("Image" + axis)
            declared = tags.get("ExifImage" + axis)
            if actual and declared and actual != declared:
                raise ValueError(f"{name}: JPEG {axis} {actual} vs EXIF {declared}")


def verify_nikon_strip(name, info):
    """Independent ExifTool check of the uncompressed primary, excluding IFD1."""
    width, height = info.get("ImageWidth"), info.get("ImageHeight")
    offset, length = info.get("StripOffsets"), info.get("StripByteCounts")
    if (
        not all(type(x) is int and x > 0 for x in (width, height, offset, length))
        or length != width * height * 3
        or offset + length > info.get("FileSize", 0)
        or info.get("Compression") != 1
        or info.get("PhotometricInterpretation") != 2
        or info.get("BitsPerSample") != "8 8 8"
        or info.get("Quality", "").strip() != "RGB"
    ):
        raise ValueError(f"{name}: expected the primary Nikon RGB strip")


def tiff_layouts(inputs):
    paths = [filename(r) for r in inputs if filename(r).suffix.upper() in TIFF]
    if not paths:
        return {}
    fields = (
        "ImageWidth",
        "ImageHeight",
        "Compression",
        "PhotometricInterpretation",
        "BitsPerSample",
        "StripOffsets",
        "StripByteCounts",
    )
    data = subprocess.check_output(
        [
            "exiftool",
            "-j",
            "-n",
            "-FileSize",
            "-Nikon:Quality",
            "-IFD0:Make",
            *[f"-IFD0:{key}" for key in fields],
            *paths,
        ],
        timeout=60,
    )
    layouts = {}
    for tags in json.loads(data):
        name = Path(tags["SourceFile"]).name
        if tags.get("Make") == "NIKON CORPORATION":
            verify_nikon_strip(name, tags)
        layouts[name] = {k: tags[k] for k in fields if k in tags}
    if set(layouts) != {path.name for path in paths}:
        raise ValueError("Missing TIFF layout audit")
    return layouts


def verify_regional(keep, omit, tags):
    a, b = tags[keep], tags[omit]
    ext = Path(keep).suffix.upper()[1:]
    brand = a["Make"].split()[0].upper()
    if (
        a["Make"] != b["Make"]
        or a["Model"] == b["Model"]
        or Path(omit).suffix.upper()[1:] != ext
        or regional_model(brand, a["Model"], ext) != regional_model(brand, b["Model"], ext)
    ):
        raise ValueError(f"Unrelated regional files: {keep}, {omit}")
    required = {"Orientation", "BitsPerSample", "ExifImageWidth", "ExifImageHeight"}
    required.add("RecordMode" if brand == "CANON" else "ImageQuality")
    if ext == "RW2":
        required.update(("RawFormat", "CropLeft", "CropTop", "CropRight", "CropBottom"))
    for field in REGIONAL_FIELDS:
        key = field.split(":")[-1]
        if a.get(key) != b.get(key) or (key in required and a.get(key) is None):
            raise ValueError(f"Regional {key} mismatch or missing: {keep}, {omit}")


def mpf_errors(tags, length):
    """Check every declared JPEG extent without following suspect offsets."""
    groups = {
        key.split(":")[0] for key in tags if re.fullmatch(r"MPImage\d+:MPImage(Start|Length)", key)
    }
    errors = []
    for group in sorted(groups):
        start = tags.get(group + ":MPImageStart")
        size = tags.get(group + ":MPImageLength")
        if (
            type(start) is not int
            or type(size) is not int
            or start < 0
            or size <= 0
            or start + size > length
        ):
            errors.append(group)
    return errors


def jpeg_layouts(inputs):
    # The unqualified orientation in the capture audit belongs to the primary.
    # Keep IFD1 and each MP image separate, even for a single JPEG input.
    paths = [filename(r) for r in inputs if filename(r).suffix.upper() in JPEG]
    if not paths:
        return {}
    data = subprocess.check_output(
        [
            "exiftool",
            "-j",
            "-q",
            "-G1",
            "-n",
            "-File:EncodingProcess",
            "-IFD1:Orientation",
            "-MPImageStart",
            "-MPImageLength",
            *paths,
        ],
        timeout=120,
    )
    layouts = {}
    for tags in json.loads(data):
        path = Path(tags["SourceFile"])
        errors = mpf_errors(tags, path.stat().st_size)
        if errors and path.name not in LIMITATIONS:
            raise ValueError(f"{path.name}: review out-of-range MPF entries {errors}")
        layouts[path.name] = {
            "jpegProcess": tags.get("File:EncodingProcess"),
            "thumbnailOrientation": tags.get("IFD1:Orientation"),
            "invalidMPF": " | ".join(errors),
        }
    if set(layouts) != {path.name for path in paths}:
        raise ValueError("Missing JPEG layout audit")
    return layouts


def audit():
    # Verify both files even when the viewer has no decoder for the RAW format.
    inputs = select("all")
    credits = {r["file"]: r for r in rows("commons.csv")}
    for row in inputs:
        verify(filename(row), row)
    layouts = jpeg_layouts(inputs)
    tiffs = tiff_layouts(inputs)
    data = subprocess.check_output(
        [
            "exiftool",
            "-j",
            "-q",
            "-FileType",
            "-DNGVersion",
            "-IFD0:SampleFormat#",
            "-NEFCompression#",
            *[f"-{key}#" for key in REGIONAL_FIELDS],
            *[f"-EXIF:{k}#" for k in FIELDS],
            *[f"-{k}" for k in HISTORY],
            *[filename(row) for row in inputs],
        ],
        timeout=180,
    )
    tags = {Path(r["SourceFile"]).name: r for r in json.loads(data)}
    for name in DIRECTIONS:
        verify_direction(name, tags[name].get("Orientation"), tags[name].get("Rotation"))
    for omit, keep in REGIONAL_PAIRS.items():
        verify_regional(keep, omit, tags)
    for raw, reference in PAIRS.items():
        verify_capture(reference, tags[raw], tags[reference])
    pairs = {ref: raw for raw, ref in PAIRS.items()}
    for row in inputs:
        name = filename(row).name
        info = tags[name] | tiffs.get(name, {})
        verify_container(name, info)
        # raw.pixls.us groups regional models and uses marketing names.
        # Retain both labels, and require exact identity for native.csv.
        if "id" in row:
            matches = info.get("Model") and info.get("Make", "").upper().startswith(
                row["make"].upper()
            )
        else:
            matches = (info.get("Make"), info.get("Model")) == (row["make"], row["model"])
        if not matches:
            raise ValueError(f"Camera identity mismatch for {name}")
        yield safe_row(
            {
                "file": name,
                "make": info["Make"],
                "model": info["Model"],
                "catalogModel": row["model"],
                "container": info.get("FileType"),
                **{
                    key: info.get(key)
                    for key in ("ImageWidth", "ImageHeight", "ExifImageWidth", "ExifImageHeight")
                },
                "compatibilityOnly": name in COMPATIBILITY,
                "limitation": LIMITATIONS.get(name),
                "compression": info.get("Compression"),
                **{
                    key: info.get(key)
                    for key in (
                        "RecordMode",
                        "ImageQuality",
                        "Quality",
                        "RawFormat",
                        "RawImageBitsPerPixel",
                        "BitDepth",
                        "ProfileDescription",
                        "YCbCrSubSampling",
                    )
                },
                "nefCompression": info.get("NEFCompression"),
                "dngVersion": info.get("DNGVersion"),
                "sampleFormat": info.get("SampleFormat"),
                **{
                    k: layouts.get(name, {}).get(k)
                    for k in ("jpegProcess", "thumbnailOrientation", "invalidMPF")
                },
                "orientation": info.get("Orientation"),
                "rotation": info.get("Rotation"),
                "pairedRaw": pairs.get(name),
                "representedBy": REGIONAL_PAIRS.get(name),
                "review": history(info),
                **{key: info.get(key) for key in HISTORY},
                "sha256": row["sha256"],
                "source": row.get("source") or download_url(row),
                **{
                    key: credits.get(name, {}).get(key)
                    for key in ("title", "author", "license", "licenseUrl")
                },
            }
        )


if __name__ == "__main__":
    records = list(audit())
    writer = csv.DictWriter(sys.stdout, fieldnames=list(records[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(records)
