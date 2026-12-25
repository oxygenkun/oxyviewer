"""Secondary ColorSync baseline for RAW and HSP detail. Leave camera verdicts intact."""

import re
import subprocess

import native_detail
from PIL import Image, ImageChops, ImageOps, ImageStat


def dimensions(path):
    info = subprocess.check_output(
        ["sips", "-g", "pixelWidth", "-g", "pixelHeight", path], text=True, timeout=30
    )
    dims = re.findall(r"(?m)^\s*pixel(Width|Height): (\d+)$", info)
    axes = dict(dims)
    if len(dims) != 2 or set(axes) != {"Width", "Height"}:
        raise ValueError("Missing system RAW dimensions")
    size = tuple(int(axes[axis]) for axis in ("Width", "Height"))
    if min(size) == 0:
        raise ValueError("Invalid system RAW dimensions")
    return size


def crop(path, output, box, orientation, *, tagged=True):
    """A RAW crop retains EXIF. An HSP wrapper has no orientation of its own."""
    left, top, right, bottom = box
    subprocess.run(
        [
            "sips",
            "-s",
            "format",
            "png",
            "--matchTo",
            "/System/Library/ColorSync/Profiles/sRGB Profile.icc",
            "--cropOffset",
            str(top),
            str(left),
            "--cropToHeightWidth",
            str(bottom - top),
            str(right - left),
            path,
            "--out",
            output,
        ],
        stdout=subprocess.DEVNULL,
        check=True,
        timeout=90,
    )
    with Image.open(output) as image:
        if image.size != (right - left, bottom - top):
            raise ValueError("Unexpected system crop dimensions")
        if image.getexif().get(274, 1) != (orientation if tagged else 1):
            raise ValueError("Unexpected system crop orientation")
        if not tagged:
            image.getexif()[274] = orientation
        return ImageOps.exif_transpose(image).convert("RGB")


def compare(path, directory, result, size, bounds=None, *, hsp_orientation=None):
    actual = native_detail.readback(result, directory)
    hsp = hsp_orientation is not None
    kind = "HSP" if hsp else "RAW"
    orientation = hsp_orientation if hsp else result.get("orientation")
    if orientation is None:
        orientation = 1
    result["systemMetalGrid"] = size
    stored = native_detail.stored_box(
        size, result["full"], result["metalRegion"], orientation, bounds
    )
    if stored is None:
        raise ValueError(f"Different system {kind} dimensions, cannot compare at 1:1")
    expected = crop(path, directory / "system-metal.png", stored, orientation, tagged=not hsp)
    if expected.size != actual.size:
        raise ValueError(f"System {kind} crop differs from Metal region dimensions")
    mae = ImageStat.Stat(ImageChops.difference(actual, expected)).mean
    result.update(
        systemMetalReference=f"ColorSync {kind} (sRGB)",
        systemMetalBox=stored,
        systemMetalMAE=mae,
        systemMetalLumaEdge=native_detail.edge_energy(expected),
        metalLumaEdge=native_detail.edge_energy(actual),
        systemMetalDifferences=[f"native system RGB MAE {max(mae):.2f} > 3"]
        if max(mae) > 3
        else [],
    )
