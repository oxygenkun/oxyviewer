"""Exercise the release GPUI host against native photos and EXIF 1–8 controls."""

import argparse
import hashlib
import io
import json
import math
import re
import subprocess
import tempfile
from contextlib import ExitStack
from fractions import Fraction
from pathlib import Path

import canon_pq
import heif_sdr
import hsp
import libraw_detail
import native_detail
import pillow_heif
import system_detail
from fetch import (
    DIRECTIONS,
    HEIF,
    HERE,
    JPEG,
    NONRAW,
    PAIRS,
    ROOT,
    SCOPES,
    TIFF,
    filename,
    rows,
    select,
    verify,
)
from PIL import Image, ImageChops, ImageCms, ImageOps, ImageStat

pillow_heif.register_heif_opener()
BINARY = HERE.parents[1] / "target/release/oxyviewer-gpui"
ACTIVE_ROWS = rows("active.csv")
ACTIVE = {r["file"]: (int(r["width"]), int(r["height"])) for r in ACTIVE_ROWS}
ACTIVE_SOURCE = {r["file"]: r["source"] for r in ACTIVE_ROWS}
LARGE = {r["file"]: (int(r["width"]), int(r["height"])) for r in rows("large.csv")}
EMBEDDED = {
    r["file"]: (r["reference"], (int(r["width"]), int(r["height"]))) for r in rows("embedded.csv")
}
HDR_PREVIEW = (1620, 1080)
HDR = {r["file"]: (int(r["width"]), int(r["height"])) for r in rows("hdr.csv")}
FIELDS = {
    "Make": "cameraMake",
    "Model": "cameraModel",
    "ISO": "iso",
    "DateTimeOriginal": "capturedAt",
    "FNumber": "aperture",
    "ExposureTime": "exposureTime",
    "FocalLength": "focalLength",
}


def exif(path):
    # Inspector exposure strings follow ExifTool's printed fractions and rounding.
    tags = [
        f"-EXIF:{key}" if key == "ExposureTime" else f"-EXIF:{key}#"
        for key in (*FIELDS, "Orientation")
    ]
    if path.suffix.upper() in HEIF:
        tags.extend(
            [
                "-CompatibleBrands#",
                "-VideoFullRangeFlag#",
                "-MatrixCoefficients#",
                "-ColorPrimaries#",
            ]
        )
    if path.suffix.upper() == ".RAF":
        tags.append("-RAF:RawImageCropTopLeft#")
    if path.suffix.upper() in {".ARW", ".ARQ"}:
        tags.extend(
            ["-SubIFD:DefaultCropOrigin#", "-SubIFD:SonyCropTopLeft#", "-SubIFD:SonyCropSize#"]
        )
    if path.suffix.upper() == ".DNG":
        tags.append("-IFD0:SampleFormat#")
    if path.suffix.upper() == ".RW2":
        tags.extend(["-IFD0:JpgFromRaw2", "-IFD0:SensorWidth#", "-IFD0:SensorHeight#"])
    if path.suffix.upper() == ".HSP":
        tags.extend(["-u", *(f"-IFD0:Exif_0x900{i}#" for i in (1, 2, 5))])
    if path.suffix.upper() == ".X3F":
        tags.extend(["-File:ImageWidth#", "-File:ImageHeight#"])
    info = json.loads(
        subprocess.check_output(
            [
                "exiftool",
                "-j",
                *tags,
                "-XMP",
                "-Rotation#",
                "-BitsPerSample#",
                "-ColorSpace#",
                "-InteropIndex#",
                "-Compression#",
                "-TransferCharacteristics#",
                "-Canon:HDR-PQ#",
                "-IFD0:ImageWidth#",
                "-IFD0:ImageHeight#",
                "-Canon:CroppedImageLeft#",
                "-Canon:CroppedImageTop#",
                "-Canon:CroppedImageWidth#",
                "-Canon:CroppedImageHeight#",
                "-Nikon:CropHiSpeed#",
                "-Nikon:CropArea#",
                "-Sony:FullImageSize#",
                "-Panasonic:PanasonicImageWidth#",
                "-Panasonic:PanasonicImageHeight#",
                "-IFD0:SensorTopBorder#",
                "-IFD0:SensorBottomBorder#",
                "-IFD0:SensorLeftBorder#",
                "-IFD0:SensorRightBorder#",
                "-IFD0:CropTop#",
                "-IFD0:CropLeft#",
                "-IFD0:CropRight#",
                "-IFD0:CropBottom#",
                "-RawImageCroppedSize#",
                "-DefaultCropSize#",
                "-JpgFromRaw",
                "-PreviewImage",
                path,
            ],
            timeout=30,
        )
    )[0]
    if "XMP" in info:
        # Keep the independent EXIF clock for exposure pairing. The inspector
        # prefers embedded XMP, which may also specify an offset or fractions.
        packet = json.loads(
            subprocess.check_output(
                ["exiftool", "-j", "-G1", "-XMP-exif:DateTimeOriginal#", path], timeout=30
            )
        )[0]
        if timestamp := packet.get("XMP-exif:DateTimeOriginal"):
            info["XMP-exif:DateTimeOriginal"] = timestamp
    if path.suffix.upper() == ".DNG" and ("PreviewImage" in info or "JpgFromRaw" in info):
        # Ricoh stores two identically named images. ExifTool's unqualified
        # PreviewImage can refer to the smaller Pentax MakerNotes picture.
        pictures = json.loads(
            subprocess.check_output(
                ["exiftool", "-j", "-G1", "-a", "-PreviewImage", "-JpgFromRaw", path], timeout=30
            )
        )[0]
        info.update({key: value for key, value in pictures.items() if ":" in key})
    return info


def metadata_errors(tags, capture):
    errors = []
    for tag, field in FIELDS.items():
        expected, actual = tags.get(tag), capture.get(field)
        if tag == "DateTimeOriginal":
            expected = tags.get("XMP-exif:DateTimeOriginal", expected)
        if expected is None and tag not in ("Make", "Model"):
            continue
        if tag in ("FNumber", "ExposureTime", "FocalLength", "ISO"):
            try:
                value = float(Fraction(str(actual).removeprefix("f/").split()[0]))
                if math.isclose(
                    value,
                    float(Fraction(str(expected))),
                    rel_tol=0 if tag in ("ISO", "ExposureTime") else 0.01,
                    abs_tol=0.05 if tag == "FocalLength" else 0,
                ):
                    continue
            except (IndexError, ValueError, ZeroDivisionError):
                pass
        elif tag == "DateTimeOriginal" and isinstance(actual, str):
            # Metadata from XMP may use ISO punctuation for the same wall time.
            # Keep offsets and subseconds significant.
            if re.sub(r"^(\d{4})-(\d{2})-(\d{2})T", r"\1:\2:\3 ", actual) == expected:
                continue
        elif expected and expected == actual:
            continue
        errors.append(f"{tag}: {actual!r} expected {expected!r}")
    return errors


def colorsync(path, canon_orientation=None, *, raw=False):
    with tempfile.TemporaryDirectory() as tmp:
        png = Path(tmp) / "reference.png"
        size_args = ["-Z", "1024"]
        if canon_orientation is not None:
            with path.open("rb") as stream:
                wrapped, coded, active = canon_pq.preview(stream.read(8 * 1024**2))
            path = Path(tmp) / "reference.heic"
            path.write_bytes(wrapped)
            size_args = []
        subprocess.run(
            [
                "sips",
                "-s",
                "format",
                "png",
                "--matchTo",
                "/System/Library/ColorSync/Profiles/sRGB Profile.icc",
                *size_args,
                path,
                "--out",
                png,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            timeout=60,
        )
        with Image.open(png) as image:
            # sips can leave the display transform on the output PNG for
            # RAW and PQ/HLG HEIF. Read that transform exactly once. A CR3
            # extracted stream instead gets its orientation from the camera.
            kind = "ColorSync sRGB"
            frame = image
            if raw and path.suffix.upper() in {".ARW", ".RW2"}:
                tags = exif(path)
                size = image.size
                if path.suffix.upper() == ".RW2":
                    # sips -Z hides the original grid. Distinguish the full
                    # sensor (including the strip) from an active-area decode.
                    size = system_detail.dimensions(path)
                    if not aspect_matches(image.size, size):
                        raise ValueError("Unexpected RW2 system grid")
                bounds = frame_bounds(path.suffix.upper(), tags, size)
                if bounds is not None and size != image.size:
                    bounds = tuple(
                        round(pos * scaled / extent)
                        for pos, scaled, extent in zip(bounds, image.size * 2, size * 2)
                    )
                if bounds is not None:
                    frame = image.crop(bounds)
                    frame.getexif()[274] = image.getexif().get(274, 1)
                    kind += " (camera crop)"
            if canon_orientation is None:
                frame = ImageOps.exif_transpose(frame)
            rgb = frame.convert("RGB")
            if canon_orientation is not None:
                if rgb.size != coded:
                    raise ValueError("Canon HEVC decoded size mismatch")
                rgb = rgb.crop((0, 0, *active))
                rgb.getexif()[274] = canon_orientation
                rgb = ImageOps.exif_transpose(rgb)
                kind = "Canon PQ PRVW (ColorSync sRGB)"
            return kind, rgb.size, rgb.resize((32, 32), Image.Resampling.BOX)


def frame_bounds(suffix, tags, size):
    """Map an uncropped camera JPEG to the camera's framing before EXIF rotation."""
    if suffix == ".RW2":
        keys = ("Left", "Top", "Right", "Bottom")
        borders = [tags.get(f"Sensor{k}Border") for k in keys]
        edges = [tags.get(f"Crop{k}") for k in keys]
        if None in borders or None in edges:
            return None
        x, y, right, bottom = borders
        # Registration to the original CFA samples places the first
        # developed pixel at SensorLeftBorder, SensorTopBorder. The OS may
        # retain right and bottom padding even at the selected aspect.
        grid = (tags.get("Model"), tags.get("SensorWidth"), tags.get("SensorHeight"), size)
        known = {
            ("DC-GH5S", 4104, 2272, (4020, 2258)): [12, 8, 4028, 2264],
            ("DC-G9", 5264, 3912, (5202, 3900)): [18, 12, 5202, 3900],
        }
        if borders == edges == known.get(grid):
            return 0, 0, right - x, bottom - y
        # The system developer sometimes returns the whole sensor, including
        # a right-hand strip. Only that exact grid uses absolute coordinates.
        if size == (tags.get("SensorWidth"), tags.get("SensorHeight")):
            if not (
                0 <= x <= edges[0] < edges[2] <= right <= size[0]
                and 0 <= y <= edges[1] < edges[3] <= bottom <= size[1]
            ):
                raise ValueError(f"Invalid sensor framing {edges} in {size}")
            return tuple(edges)
        w, h = right - x, bottom - y
        left, top, right, bottom = edges
        bounds = left - x, top - y, right - x, bottom - y
    elif suffix == ".ARW":
        fields = ("DefaultCropOrigin", "DefaultCropSize", "SonyCropTopLeft", "SonyCropSize")
        values = [str(tags.get(k, "")).split() for k in fields]
        if any(len(pair) != 2 or not all(v.isdecimal() for v in pair) for pair in values):
            return None
        (x, y), (w, h), (left, top), (cw, ch) = [tuple(map(int, pair)) for pair in values]
        # Some cameras reset the origin on an unchanged axis.
        dx = 0 if left == 0 and w == cw else left - x
        dy = 0 if top == 0 and h == ch else top - y
        bounds = dx, dy, dx + cw, dy + ch
    elif suffix == ".CR3":
        w, h = tags.get("ImageWidth"), tags.get("ImageHeight")
        x, y, cw, ch = (tags.get(f"CroppedImage{k}") for k in ("Left", "Top", "Width", "Height"))
        if None in (x, y, w, h, cw, ch):
            return None
        bounds = x, y, x + cw, y + ch
    else:
        return None
    left, top, right, bottom = bounds
    if not (0 <= left < right <= w and 0 <= top < bottom <= h):
        raise ValueError(f"Invalid {suffix} framing {bounds} in {w}x{h}")
    if aspect_matches(size, (right - left, bottom - top)) or not aspect_matches(size, (w, h)):
        return None
    return tuple(
        round(pos * length / extent) for pos, length, extent in zip(bounds, size * 2, (w, h, w, h))
    )


def camera_jpegs(tags):
    return {
        key: int(match[1])
        for key, value in tags.items()
        if key.split(":")[-1] in ("PreviewImage", "JpgFromRaw", "JpgFromRaw2")
        and (":" in key or not any(name.endswith(":" + key) for name in tags))
        and (match := re.search(r"(\d+) bytes", value))
    }


def embedded_jpeg(path, tags):
    sizes = camera_jpegs(tags)
    if not sizes:
        return None
    kind = max(sizes, key=sizes.get)
    data = subprocess.check_output(["exiftool", "-b", f"-{kind}", path], timeout=30)
    with Image.open(io.BytesIO(data)) as image:
        bounds = frame_bounds(path.suffix.upper(), tags, image.size)
    # Some camera previews omit all color tags. Use independent RAW metadata
    # only for the families that declare a color space for the JPEG.
    suffix = path.suffix.upper()
    adobe = (
        suffix == ".ARW" and tags.get("ColorSpace") == 65535 and tags.get("InteropIndex") == "R03"
    ) or (suffix == ".CR3" and tags.get("ColorSpace") == 2 and tags.get("HDR-PQ") != 1)
    return native_detail.EmbeddedJPEG(kind, data, bounds, tags.get("Orientation", 1), adobe)


def reference(path, tags, *, embedded=None):
    suffix = path.suffix.upper()
    kind = "primary"
    if suffix in HEIF and tags.get("TransferCharacteristics") in (16, 18):
        # A plain HEVC decode retains PQ/HLG transfer values. Use a separate
        # color-managed SDR rendition before comparing with the desktop.
        return colorsync(path)
    if suffix in HEIF | JPEG | TIFF:
        source = path
    else:
        # Largest in-camera JPEG, never the application's chosen candidate.
        embedded = embedded or embedded_jpeg(path, tags)
        if embedded is None and suffix == ".CR3" and tags.get("HDR-PQ") == 1:
            return colorsync(path, tags.get("Orientation", 1))
        if embedded is None and suffix == ".DNG" and tags.get("DefaultCropSize"):
            # CinemaDNG may contain only CFA data. Use the OS rendering and
            # identify it explicitly rather than implying a camera JPEG exists.
            _, size, rgb = colorsync(path, raw=True)
            return "DNG system rendering (ColorSync sRGB)", size, rgb
        if embedded is None:
            raise ValueError("No independent in-camera JPEG reference")
        kind = embedded.kind
        source = io.BytesIO(embedded.data)
    with Image.open(source) as image:
        # HEIF applies irot/imir and Pillow TIFF already presents the
        # oriented raster. An embedded RAW preview uses the RAW orientation.
        orientation = 1 if suffix in HEIF | TIFF else tags.get("Orientation", 1)
        bounds = embedded.bounds if embedded else frame_bounds(suffix, tags, image.size)
        if bounds is not None:
            kind += " (camera crop)"
            frame = image.crop(bounds)
        else:
            frame = image
        width, height = frame.size
        frame.draft("RGB", (512, 512))
        frame.load()
        frame.getexif()[274] = orientation
        oriented = ImageOps.exif_transpose(frame)
        oriented = native_detail.to_srgb(
            image, oriented, embedded.parent_adobe_rgb if embedded else False
        )
        size = (height, width) if orientation >= 5 else (width, height)
        return kind, size, oriented.convert("RGB").resize((32, 32), Image.Resampling.BOX)


def aspect_matches(actual_size, expected_size):
    w, h = actual_size
    x, y = expected_size
    # Same 1% rounding/crop tolerance as oxy_media::preview_aspect_matches.
    return min(x, y, w, h) > 0 and abs(w * y - h * x) * 100 <= max(w * y, h * x)


def check_crop(result, tags):
    # Embedded JPEGs can cover the whole sensor even in a 1:1 shooting mode.
    suffix = Path(result["file"]).suffix.upper()
    if suffix in {".CR2", ".CR3"}:
        crop = [tags.get("CroppedImageWidth"), tags.get("CroppedImageHeight")]
    elif suffix == ".RW2":
        # The maker note can describe the entire active sensor even in a
        # square or panoramic mode. IFD0 records the selected rectangle.
        edges = [tags.get(f"Crop{key}") for key in ("Left", "Top", "Right", "Bottom")]
        if all(isinstance(v, int) and v >= 0 for v in edges):
            left, top, right, bottom = edges
            crop = [right - left, bottom - top]
            if min(crop) <= 0:
                result["errors"].append("invalid RW2 crop bounds")
                return
        else:
            crop = [tags.get("PanasonicImageWidth"), tags.get("PanasonicImageHeight")]
    elif suffix == ".X3F":
        # The X3F header independently bounds the camera JPEG selected for full.
        crop = [tags.get("ImageWidth"), tags.get("ImageHeight")]
        if not all(isinstance(v, int) and v > 0 for v in crop):
            result["errors"].append("missing X3F canvas")
            return
    elif suffix == ".NEF":
        # CropHiSpeed describes the shooting mode even when the file is
        # a medium or small RAW. CropArea describes the stored frame.
        crop = str(tags.get("CropHiSpeed", "")).split()[3:5]
        if "CropArea" in tags:
            area = str(tags["CropArea"]).split()
            if (
                len(area) != 4
                or not all(v.isdecimal() for v in area)
                or min(map(int, area[2:])) == 0
            ):
                result["errors"].append("invalid NEF CropArea")
                return
            if (
                len(crop) == 2
                and all(v.isdecimal() for v in crop)
                and not aspect_matches(list(map(int, crop)), list(map(int, area[2:])))
            ):
                result["errors"].append("NEF CropArea conflicts with CropHiSpeed")
            crop = area[2:]
    elif suffix in {".RAF", ".DNG", ".ARW", ".ARQ"}:
        # Sony DefaultCropSize can still describe the entire sensor.
        key = {
            ".RAF": "RawImageCroppedSize",
            ".DNG": "DefaultCropSize",
            ".ARW": "FullImageSize",
            ".ARQ": "FullImageSize",
        }[suffix]
        crop = str(tags.get(key, "")).split()
    else:
        return
    if len(crop) != 2 or not all(str(v).isdecimal() for v in crop):
        return
    size = list(map(int, crop))
    if min(size) == 0:
        return
    if tags.get("Orientation") in (5, 6, 7, 8):
        size.reverse()
    result["cameraCrop"] = size
    exact = suffix == ".X3F" or (suffix == ".NEF" and "CropArea" in tags)
    if exact and "full" in result:
        result["nativeSize"] = size
        if list(result["full"]) != size:
            result["errors"].append(f"full size {result['full']} vs native {size}")
    for name in ("preview", "thumbnail", "full"):
        if name in result and not aspect_matches(result[name], size):
            w, h = result[name]
            result["errors"].append(f"{name} {w}x{h} vs camera crop {size[0]}x{size[1]}")


def compare(actual_size, expected_size, actual, expected, limit):
    errors = []
    if not aspect_matches(actual_size, expected_size):
        w, h = actual_size
        x, y = expected_size
        errors.append(f"aspect {w}x{h} vs {x}x{y}")
    mae = ImageStat.Stat(ImageChops.difference(actual, expected)).mean
    if max(mae) > limit:
        errors.append(f"RGB MAE {max(mae):.2f} > {limit}")
    return errors, mae


def verify_direction(name, orientation, rotation):
    observed = {"orientation": orientation, "rotation": rotation}
    for key, expected in DIRECTIONS.get(name, {}).items():
        if observed[key] != expected:
            raise ValueError(f"{name} {key} {observed[key]} expected {expected}")


def verify_capture(name, tags, other):
    for tag in (
        "Make",
        "Model",
        "DateTimeOriginal",
        "ISO",
        "FNumber",
        "ExposureTime",
        "Orientation",
    ):
        if tags.get(tag) is None or tags[tag] != other.get(tag):
            raise ValueError(f"Capture mismatch with {name}: {tag}")


def paired_reference(name, tags):
    # Only match verified manifest entries, never a loose file by similar name.
    row = next(r for r in rows("native.csv") if r["file"] == name)
    path = filename(row)
    verify(path, row)
    other = exif(path)
    verify_capture(name, tags, other)
    kind, size, pixels = reference(path, other)
    return path, other, (f"{name} ({kind})", size, pixels)


def transition(result, directory):
    """Identify a likely rotation or reflection introduced by the detail upgrade."""
    if "preview" not in result or "full" not in result:
        return
    if not aspect_matches(result["preview"], result["full"]):
        result["errors"].append("preview to full aspect changed")
    with (
        Image.open(directory / "preview.png") as preview,
        Image.open(directory / "full.png") as full,
    ):
        base, detail = preview.convert("RGB"), full.convert("RGB")

    def distance(image):
        return sum(ImageStat.Stat(ImageChops.difference(image, detail)).mean) / 3

    same = distance(base)
    best, transform = min((distance(base.transpose(t)), t.name) for t in Image.Transpose)
    result["transition"] = {"identityMAE": same, "alternativeMAE": best, "alternative": transform}
    # Require a clear improvement to avoid asserting a direction for flat or symmetric scenes.
    if same - best > 2 and best < same * 0.75:
        result["errors"].append(f"preview to full likely {transform}")


def check_delivery(probe, full):
    """Reject incomplete measurements even when the host emitted no error."""
    attempts = probe.get("ms")
    if (
        not isinstance(attempts, list)
        or len(attempts) != 2
        or not all(isinstance(entry, dict) for entry in attempts)
    ):
        raise ValueError("Expected first and repeat measurements")
    for index, entry in enumerate(attempts):
        stages = ["metadata", "thumbnail", "preview"]
        if full and index == 0:
            stages.append("full")
        for stage in stages:
            duration = entry.get(stage)
            if duration is not None and (
                type(duration) not in (int, float) or not math.isfinite(duration) or duration < 0
            ):
                raise ValueError(f"Invalid {stage} time for attempt {index + 1}")
            key = "capture" if stage == "metadata" else stage
            if (duration is None or probe.get(key) is None) and not any(
                e.startswith(stage + " ") for e in probe["errors"]
            ):
                probe["errors"].append(f"{stage} missing result for attempt {index + 1}")


def check(path, directory, pair=None, full=False):
    tags = exif(path)
    result = {
        "file": path.name,
        "model": tags.get("Model"),
        "make": tags.get("Make"),
        "orientation": tags.get("Orientation"),
        "rotation": tags.get("Rotation"),
        "errors": [],
    }
    result["encoding"] = {
        key: tags[key]
        for key in (
            "BitsPerSample",
            "SampleFormat",
            "ColorSpace",
            "InteropIndex",
            "Compression",
            "TransferCharacteristics",
        )
        if key in tags
    }
    try:
        run = subprocess.run(
            [BINARY, "--camera-quality-full" if full else "--camera-quality", path, directory],
            check=False,
            capture_output=True,
            text=True,
            timeout=150 if full else 90,
        )
        if run.returncode:
            raise ValueError(run.stderr.strip()[-500:] or f"probe exit {run.returncode}")
        probe = json.loads(run.stdout.splitlines()[-1])
        if "errors" not in probe or "ms" not in probe:
            raise ValueError("Invalid camera probe response")
        check_delivery(probe, full)
        result.update(probe)
        if full:
            result["delivery"] = [
                line
                for line in run.stdout.splitlines()
                if line.startswith(("delivery=", "full_backend="))
            ]
            transition(result, directory)
        check_crop(result, tags)
        if probe.get("capture") is not None:
            result["errors"].extend(metadata_errors(tags, probe["capture"]))
        if not {"preview", "thumbnail", "full"}.intersection(probe):
            return result
        embedded = None
        if "full" in probe and path.suffix.upper() not in NONRAW and delivered_embedded(result):
            embedded = embedded_jpeg(path, tags)
        source, source_tags, sample = (
            paired_reference(pair, tags)
            if pair
            else (path, tags, reference(path, tags, embedded=embedded))
        )
        kind, size, expected = sample
        if path.suffix.upper() in HEIF and (heif_sdr.limited(tags) or heif_sdr.lumix(tags)):
            # Keep the disagreement between independent readers observable.
            pillow = expected
            kind, size, expected = heif_sdr.reference(path, tags)
            result["pillowVsFFmpegMAE"] = ImageStat.Stat(
                ImageChops.difference(pillow, expected)
            ).mean
        result.update(reference=kind, referenceSize=size)
        if "full" in probe:
            native_detail.compare(
                result, directory, source, bool(pair), source_tags, embedded=embedded
            )
            if pair and delivered_embedded(result) and not result.get("companionDimensionsDiffer"):
                native_detail.compare_paired_source(result, directory, path, tags, embedded)
        if "full" in probe and path.suffix.upper() in HEIF | JPEG | TIFF:
            with Image.open(path) as image:
                native = image.size if path.suffix.upper() in HEIF else size
            result["nativeSize"] = native
            if tuple(probe["full"]) != native:
                result["errors"].append(f"full size {probe['full']} vs native {native}")
        for name, limit in [("preview", 3), ("thumbnail", 8), ("full", 3)]:
            if name not in probe:
                continue
            if name == "full" and path.suffix.upper() == ".HSP":
                size, expected = hsp.reference(path, tags)
                result.update(nativeSize=size, fullReference="FFmpeg HEVC HLG to sRGB (perceptual)")
                if tuple(probe[name]) != size:
                    result["errors"].append(f"full size {probe[name]} vs native {size}")
            with Image.open(directory / f"{name}.png") as sample:
                errors, mae = compare(probe[name], size, sample.convert("RGB"), expected, limit)
            result[f"{name}MAE"] = mae
            result["errors"].extend(f"{name} {error}" for error in errors)
    except (
        ValueError,
        OSError,
        IndexError,
        Image.DecompressionBombError,
        subprocess.SubprocessError,
        ImageCms.PyCMSError,
    ) as error:
        result["errors"].append(str(error))
    return result


def controls(directory, *, tiff=False):
    # Strong asymmetric edges expose both reflections and 180 degree mistakes.
    chart = Image.new("RGB", (960, 640))
    for i, color in enumerate(["#d02020", "#20b030", "#2030a0", "#f0d060"]):
        x, y = i % 2 * 480, i // 2 * 320
        chart.paste(color, (x, y, x + 480, y + 320))
    profiles = Path("/System/Library/ColorSync/Profiles")
    for orientation in range(1, 9):
        tags = Image.Exif()
        tags[271], tags[272], tags[274] = "Test", "Control", orientation
        if not tiff and orientation == 7:
            # No ICC. A reflected DCF option file catches shared assumptions
            # about color even if camera fixtures disappear upstream.
            tags[0x8769] = {0xA001: 65535, 0xA005: {1: "R03"}}
        suffix = ".tif" if tiff else ".jpg"
        path = directory / f"orientation-{orientation}{suffix}"
        profile = {6: "Display P3.icc", 8: "AdobeRGB1998.icc"}.get(orientation)
        icc = (profiles / profile).read_bytes() if profile else None
        options = {"compression": "tiff_lzw"} if tiff else {"quality": 95}
        chart.save(path, exif=tags, icc_profile=icc, **options)
        yield path


def summary(results):
    stats = {}
    for index, run in enumerate(["first", "repeat"]):
        for key in ["metadata", "thumbnail", "preview", "full"]:
            times = sorted(
                row["ms"][index][key] for row in results if "ms" in row and key in row["ms"][index]
            )
            if times:
                stats[f"{run}.{key}"] = {
                    "count": len(times),
                    **{
                        f"p{p}": round(times[math.ceil(len(times) * p / 100) - 1], 3)
                        for p in (50, 95, 100)
                    },
                }
    return stats


def check_hdr(result, native, full):
    # Active area excludes coded HEVC padding. A full-resolution sensor
    # development or a second use of the preview is detectable by its extent.
    for key, expected in (("thumbnail", (512, 341)), ("preview", HDR_PREVIEW)):
        if tuple(result.get(key, ())) != expected:
            result["errors"].append(f"{key} {result.get(key)} vs camera {expected}")
    if full:
        result["nativeSize"] = native
        if tuple(result.get("full", ())) != native:
            result["errors"].append(f"full {result.get('full')} vs camera {native}")

        name = result.get("file", "")
        comparison = "sourceMetalComparison" if name in PAIRS else "metalComparison"
        if name.upper().endswith(".CR3") and (
            result.get(comparison) != "embedded PQ grid" or not delivered_embedded(result)
        ):
            result["errors"].append("missing native Canon PQ grid comparison")


def delivered_embedded(result):
    return any(
        line.startswith("delivery=artifact kind=Embedded ") for line in result.get("delivery", [])
    )


def check_active(result, native):
    # The manifest fixes the oriented camera frame independently of the
    # chosen decoder. An uncropped border can easily pass an aspect test.
    result["nativeSize"] = native
    source = ACTIVE_SOURCE.get(result.get("file"))
    if source == "sensor" and not delivered_sensor(result):
        result["errors"].append("expected full detail from the RAW sensor")
    if source == "embedded" and not delivered_embedded(result):
        result["errors"].append("expected full detail from the embedded camera image")
    for key in ("cameraCrop", "full"):
        if tuple(result.get(key, ())) != native:
            result["errors"].append(f"{key} {result.get(key)} vs active frame {native}")

    if (
        result.get("reference") in {"JpgFromRaw", "JpgFromRaw2"}
        and tuple(result.get("referenceSize", ())) == native
        and not delivered_embedded(result)
    ):
        result["errors"].append(f"native {result['reference']} was not used for full detail")


def check_embedded(result, expected):
    kind, size = expected
    if result.get("reference") != kind or tuple(result.get("referenceSize", ())) != size:
        result["errors"].append(f"expected camera reference {kind} {size}")
    if (
        not delivered_embedded(result)
        or tuple(result.get("full", ())) != size
        or result.get("metalComparison") != "embedded JPEG"
    ):
        result["errors"].append(f"missing native embedded JPEG comparison at {size}")


def check_large(result, native):
    # Extra sensor margins can preserve aspect yet change the frame and the
    # developer selected by the native-detail policy. Require the exact crop.
    w, h = result["full"]
    if (w, h) != native:
        result["errors"].append(f"full {w}x{h} vs native crop {native}")
    for key, edge in [("pages", 4096), ("tiles", 1024)]:
        expected = math.ceil(w / edge) * math.ceil(h / edge)
        if result.get(key) != expected:
            result["errors"].append(f"expected {expected} {key}, got {result.get(key)}")
    first = result.get("firstPageMs", -1)
    if not math.isfinite(first) or first <= 0:
        result["errors"].append("invalid first page latency")
    # Older reports retain the first page only.
    if "pageMs" in result and (
        len(result["pageMs"]) != result.get("pages")
        or any(not math.isfinite(ms) or ms <= 0 for ms in result["pageMs"])
    ):
        result["errors"].append("invalid region latencies")


def delivered_sensor(result):
    return any(
        line.startswith("delivery=artifact kind=Developed origin=Some(RawSensor)")
        for line in result.get("delivery", [])
    )


def system_comparison(path, directory, result):
    """Secondary diagnostic only. Keep the original camera comparison intact."""
    suffix = path.suffix.upper()
    if "full" not in result or (suffix != ".HSP" and not delivered_sensor(result)):
        return
    with ExitStack() as stack:
        source = path
        hsp_orientation = None
        try:
            if suffix == ".HSP":
                tags = exif(path)
                source, grid = stack.enter_context(hsp.colorsync_source(path, tags))
                hsp_orientation = tags["Orientation"]
                kind = "HSP HEVC via ColorSync sRGB"
                size = grid[::-1] if hsp_orientation in (6, 8) else grid
                expected = hsp.colorsync_sample(source, grid, hsp_orientation)
            else:
                kind, size, expected = colorsync(path, raw=True)
            with Image.open(directory / "full.png") as sample:
                errors, mae = compare(result["full"], size, sample.convert("RGB"), expected, 3)
            result.update(
                fullSystemReference=kind,
                systemSize=size,
                fullSystemMAE=mae,
                systemDifferences=errors,
            )
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            result["systemDifferences"] = [str(error)]
            return
        if "metalRegion" not in result:
            return
        try:
            if suffix != ".HSP":
                grid = system_detail.dimensions(path)
            bounds = frame_bounds(suffix, exif(path), grid) if suffix in {".ARW", ".RW2"} else None
            system_detail.compare(
                source, directory, result, grid, bounds, hsp_orientation=hsp_orientation
            )
        except (ValueError, OSError, subprocess.SubprocessError) as error:
            result["systemMetalDifferences"] = [str(error)]


def run_case(path, row=None, full=False, system_raw=False, libraw_reference=False):
    try:
        if row:
            verify(path, row)
        with tempfile.TemporaryDirectory() as tmp:
            directory = Path(tmp) / "probe"
            result = check(path, directory, PAIRS.get(path.name) if row else None, full)
            if system_raw:
                system_comparison(path, directory, result)
            if libraw_reference and row and path.name in libraw_detail.GRIDS:
                try:
                    libraw_detail.compare(path, directory, result, exif(path))
                except (ValueError, KeyError, OSError, subprocess.SubprocessError) as error:
                    result["errors"].append(f"LibRaw reference: {error}")
        if row:
            result["sha256"] = row["sha256"]
            if path.name in HDR:
                check_hdr(result, HDR[path.name], full)
            if full and path.name in ACTIVE:
                check_active(result, ACTIVE[path.name])
            if full and path.name in EMBEDDED:
                check_embedded(result, EMBEDDED[path.name])
            if full and path.name in LARGE and "full" in result:
                check_large(result, LARGE[path.name])
        return result
    except (ValueError, OSError, IndexError, subprocess.SubprocessError) as error:
        return {"file": path.name, "errors": [str(error)]}


def coverage(results):
    matrix = {}
    for result in results:
        if not result.get("make") or not result.get("model"):
            continue
        model = (result["make"], result["model"])
        entry = matrix.setdefault(
            model, {"formats": set(), "orientations": set(), "rotations": set(), "failures": set()}
        )
        entry["formats"].add(Path(result["file"]).suffix[1:].upper())
        if result["errors"]:
            entry["failures"].add(result["file"])
        for name in ("orientation", "rotation"):
            if result.get(name) is not None:
                entry[name + "s"].add(result[name])
    return [
        {"make": make, "model": model, **{key: sorted(values) for key, values in entry.items()}}
        for (make, model), entry in sorted(matrix.items())
    ]


def positive_ms(value):
    ms = float(value)
    if not math.isfinite(ms) or ms <= 0:
        raise argparse.ArgumentTypeError("Expected a finite positive duration in milliseconds")
    return ms


def overruns(attempts, budgets):
    return [
        f"{stage} {label} >= {limit:g} ms"
        for stage, limits in budgets.items()
        if limits is not None
        for attempt, label, limit in zip(attempts, ("first", "repeat"), limits, strict=True)
        if stage in attempt and attempt[stage] >= limit
    ]


def binary_digest():
    with BINARY.open("rb") as stream:
        return hashlib.file_digest(stream, "sha256").hexdigest()


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("paths", nargs="*", type=Path)
    parser.add_argument("--pinned", nargs="+", metavar="FILE", help="Test selected manifest names")
    parser.add_argument(
        "--scope",
        choices=(*SCOPES, "available", "controls", "tiff-controls"),
        default="smoke",
    )
    parser.add_argument(
        "--enforce-budgets",
        action="store_true",
        help="Fail on preview or configured metadata and thumbnail budget overruns",
    )
    for stage in ("metadata", "thumbnail"):
        parser.add_argument(
            f"--{stage}-ms",
            type=positive_ms,
            nargs=2,
            metavar=("FIRST", "REPEAT"),
            help=f"Flag {stage} service times at or above these per-photo limits",
        )
    parser.add_argument(
        "--full",
        action="store_true",
        help="Also check full-resolution Loupe tiles and the transition from preview",
    )
    parser.add_argument(
        "--system-raw",
        action="store_true",
        help="Also compare developed RAW and HSP detail to sips, retaining camera failures",
    )
    parser.add_argument(
        "--libraw-reference",
        action="store_true",
        help="Also check pinned LibRaw deliveries with rawpy (automatic for --scope libraw)",
    )
    parser.add_argument("--report", type=Path)
    args = parser.parse_args()
    budgets = {
        "preview": (800, 150),
        "metadata": args.metadata_ms,
        "thumbnail": args.thumbnail_ms,
    }
    if args.scope == "libraw":
        args.libraw_reference = True
    if args.libraw_reference:
        if not args.full or args.paths:
            parser.error("LibRaw comparisons require --full and pinned inputs")
        try:
            __import__("rawpy")
        except ImportError:
            parser.error("Install tests/cameras/requirements-rawpy.txt to check LibRaw delivery")
    if args.system_raw and not args.full:
        parser.error("--system-raw requires --full")
    if (args.paths and args.pinned) or ((args.paths or args.pinned) and args.scope != "smoke"):
        parser.error("Choose explicit paths, pinned names or a scope")
    if not args.report:
        name = (
            "photos"
            if args.paths or args.pinned
            else "results"
            if args.scope == "all"
            else args.scope
        )
        args.report = ROOT / (name + ("-full.json" if args.full else ".json"))
    if not BINARY.is_file():
        parser.error("Build the release quality-check binary first")
    cases = [(path, None) for path in args.paths]
    if args.pinned:
        catalog = {filename(r).name: r for r in select("all")}
        unknown = set(args.pinned) - catalog.keys()
        if unknown:
            parser.error(f"Unknown manifest names: {sorted(unknown)}")
        cases = [(filename(catalog[name]), catalog[name]) for name in args.pinned]
    missing = []
    if not cases and args.scope not in ("controls", "tiff-controls"):
        for row in select(args.scope):
            path = filename(row)
            if args.scope == "available" and not path.is_file():
                missing.append(path.name)
                continue
            cases.append((path, row))
        if not cases:
            parser.error("No camera samples found")
    if args.libraw_reference and not any(path.name in libraw_detail.GRIDS for path, _ in cases):
        parser.error("No pinned LibRaw references in this selection")
    build = binary_digest()
    results = []
    camera_count = len(cases)
    with tempfile.TemporaryDirectory() as tmp:
        if not args.paths and not args.pinned:
            cases.extend(
                (path, None) for path in controls(Path(tmp), tiff=args.scope == "tiff-controls")
            )
        for path, row in cases:
            if not path.is_file():
                missing.append(path.name)
            result = run_case(path, row, args.full, args.system_raw, args.libraw_reference)
            if row:
                if "orientation" in result:
                    try:
                        verify_direction(path.name, result["orientation"], result["rotation"])
                    except ValueError as error:
                        result["errors"].append(str(error))
                result["catalogModel"] = row["model"]
                result["mode"] = row.get("mode")
            if "ms" in result:
                if (
                    args.scope == "regression"
                    and path.suffix.upper() in HEIF
                    and not result["ms"][1].get("reused")
                ):
                    result["errors"].append("HIF preview was not reused")
                result["overBudget"] = overruns(result["ms"], budgets)
                if args.enforce_budgets:
                    result["errors"].extend(result["overBudget"])
            results.append(result)
            print(path.name, result["errors"] or "ok", flush=True)
    if binary_digest() != build:
        parser.error("Release binary changed during the run, repeat the checks")
    cameras = results[:camera_count]
    stats = summary(cameras)
    args.report.parent.mkdir(parents=True, exist_ok=True)
    args.report.write_text(
        json.dumps(
            {
                "binarySha256": build,
                "ms": stats,
                "budgetsMs": {k: v for k, v in budgets.items() if v is not None},
                "coverage": coverage(cameras),
                "missing": missing,
                "results": results,
            },
            indent=2,
        )
        + "\n"
    )
    failures = sum(bool(r["errors"]) for r in results)
    print(f"{len(results)} checked, {failures} failed, {len(missing)} missing. {args.report}")
    if stats:
        print(stats)
    return int(bool(failures))


if __name__ == "__main__":
    raise SystemExit(main())
