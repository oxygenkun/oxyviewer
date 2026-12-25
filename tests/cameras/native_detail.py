"""Check a 1:1 GPU readback against an independently decoded camera image."""

import io
import subprocess
from dataclasses import dataclass

import canon_pq
import heif_sdr
import hsp
from fetch import HEIF, JPEG, TIFF
from PIL import Image, ImageChops, ImageCms, ImageOps, ImageStat


@dataclass(frozen=True)
class EmbeddedJPEG:
    kind: str
    data: bytes
    bounds: tuple[int, int, int, int] | None
    orientation: int
    parent_adobe_rgb: bool = False

    def patch(self, full, box):
        with Image.open(io.BytesIO(self.data)) as image:
            if image.format not in ("JPEG", "MPO"):
                raise ValueError("Expected an embedded camera JPEG")
            return oriented_patch(
                image, full, box, self.orientation, self.bounds, self.parent_adobe_rgb
            )


def jpeg_patch(source, full, box):
    # Map only the readback to stored coordinates. Avoid a second complete
    # oriented buffer for 96 MP and 102 MP JPEGs.
    with Image.open(source) as image:
        # Multi-picture camera JPEGs expose the primary image as MPO frame zero.
        if image.format not in ("JPEG", "MPO"):
            raise ValueError("Expected a JPEG for the native comparison")
        return oriented_patch(image, full, box, image.getexif().get(274, 1))


def stored_box(size, full, box, orientation, bounds=None):
    """Inverse EXIF mapping into the original unrotated, uncropped raster."""
    if type(orientation) is not int or orientation not in range(1, 9):
        raise ValueError("Invalid image orientation")
    left, top, right, bottom = bounds or (0, 0, *size)
    if not (0 <= left < right <= size[0] and 0 <= top < bottom <= size[1]):
        raise ValueError("Invalid camera JPEG crop")
    w, h = right - left, bottom - top
    if tuple(full) != ((h, w) if orientation >= 5 else (w, h)):
        return None
    x, y, width, height = box
    if orientation >= 5:
        x, y, width, height = y, x, height, width
    if orientation in (2, 3, 7, 8):
        x = w - x - width
    if orientation in (3, 4, 6, 7):
        y = h - y - height
    x, y = x + left, y + top
    return x, y, x + width, y + height


def to_srgb(image, pixels, parent_adobe_rgb=False):
    """Interpret only JPEG DCF hints. HEIF transfer functions are container-defined."""
    if profile := image.info.get("icc_profile"):
        source = io.BytesIO(profile)
    elif image.format in ("JPEG", "MPO"):
        exif = image.getexif()
        space = exif.get_ifd(0x8769).get(0xA001)
        adobe = (
            space == 2
            or (space == 65535 and exif.get_ifd(0xA005).get(1) == "R03")
            or (space is None and parent_adobe_rgb)
        )
        if not adobe:
            return pixels.convert("RGB")
        source = "/System/Library/ColorSync/Profiles/AdobeRGB1998.icc"
    else:
        return pixels.convert("RGB")
    return ImageCms.profileToProfile(
        pixels,
        source,
        ImageCms.createProfile("sRGB"),
        outputMode="RGB",
        renderingIntent=ImageCms.Intent.RELATIVE_COLORIMETRIC,
    )


def oriented_patch(image, full, box, orientation, bounds=None, parent_adobe_rgb=False):
    stored = stored_box(image.size, full, box, orientation, bounds)
    if stored is None:
        return None
    crop = image.crop(stored)
    crop.getexif()[274] = orientation
    crop = ImageOps.exif_transpose(crop)
    return to_srgb(image, crop, parent_adobe_rgb)


def heif_patch(source, tags, full, box, directory):
    if tags.get("TransferCharacteristics") in (16, 18):
        # Keep all encoded pixels. The smaller reference used to compare
        # whole frames cannot check native detail. PNG may retain orientation.
        png = directory / "native-srgb.png"
        subprocess.run(
            [
                "sips",
                "-s",
                "format",
                "png",
                "--matchTo",
                "/System/Library/ColorSync/Profiles/sRGB Profile.icc",
                source,
                "--out",
                png,
            ],
            check=True,
            stdout=subprocess.DEVNULL,
            timeout=90,
        )
        with Image.open(png) as frame:
            return oriented_patch(frame, full, box, frame.getexif().get(274, 1))
    if heif_sdr.limited(tags) or heif_sdr.lumix(tags):
        _, display, pixels = heif_sdr.reference(source, tags, region=box)
        return pixels if tuple(full) == display else None
    # Pillow HEIF decodes irot and imir as part of loading the primary image.
    with Image.open(source) as image:
        if image.format != "HEIF":
            raise ValueError("Expected HEIF primary")
        return oriented_patch(image, full, box, 1)


def edge_energy(image):
    """Mean absolute luma difference of horizontal and vertical neighbors."""
    gray = image.convert("L")
    w, h = image.size
    total = count = 0
    for x, y in ((1, 0), (0, 1)):
        if w <= x or h <= y:
            continue
        first = gray.crop((0, 0, w - x, h - y))
        second = gray.crop((x, y, w, h))
        total += ImageStat.Stat(ImageChops.difference(first, second)).sum[0]
        count += first.width * first.height
    return total / count if count else 0.0


def lost_detail(actual, reference):
    """Ignore near-flat areas where quantization dominates the edge ratio."""
    return reference >= 0.5 and actual < reference * 0.75


def readback(result, directory):
    box = result.get("metalRegion")
    if not isinstance(box, list) or len(box) != 4 or any(type(n) is not int for n in box):
        raise ValueError("Missing or invalid native Metal region")
    x, y, w, h = box
    fw, fh = result["full"]
    if x < 0 or y < 0 or not 0 < w <= 512 or not 0 < h <= 384 or x + w > fw or y + h > fh:
        raise ValueError("Metal region outside displayed frame")
    with Image.open(directory / "full-metal.png") as shot:
        if shot.size != (w, h):
            raise ValueError("Metal readback dimensions differ from reported region")
        return shot.convert("RGB")


def compare_paired_source(result, directory, source, tags, embedded):
    """Keep the companion diagnostic and separately require the actual embedded source."""
    trial = {
        "full": result["full"],
        "metalRegion": result["metalRegion"],
        "errors": result["errors"],
    }
    compare(trial, directory, source, False, tags, embedded=embedded)
    if "metalMAE" not in trial:
        raise ValueError("Missing same-size embedded reference for paired RAW")
    result.update(
        sourceMetalComparison=trial["metalComparison"],
        sourceMetalMAE=trial["metalMAE"],
        sourceLumaEdge=trial["referenceLumaEdge"],
    )


def compare(result, directory, source, paired, tags=None, *, embedded=None):
    """Source is the verified companion for a RAW pair or the primary photo."""
    actual = readback(result, directory)
    box = result["metalRegion"]
    suffix = source.suffix.upper()
    if suffix in JPEG:
        kind = "JPEG"
        reference = jpeg_patch(source, result["full"], box)
    elif suffix in HEIF:
        if tags is None:
            raise ValueError("Missing HEIF reference metadata")
        kind = "HEIF"
        reference = heif_patch(source, tags, result["full"], box, directory)
    elif suffix == ".HSP":
        kind = "HSP"
        display, reference = hsp.reference(source, tags, region=box)
        if tuple(result["full"]) != display:
            raise ValueError("HSP display size changed at native detail")
    elif suffix in TIFF:
        kind = "TIFF"
        with Image.open(source) as image:
            if image.format != kind:
                raise ValueError("Expected TIFF primary")
            # Native Pillow TIFF loader applies the stored orientation itself.
            image.load()
            reference = oriented_patch(image, result["full"], box, 1)
    elif suffix == ".CR3" and tags and tags.get("HDR-PQ") == 1 and not paired:
        kind = "embedded PQ grid"
        reference = canon_pq.native_patch(source, tags, result["full"], box, directory)
    elif embedded is not None:
        kind = "embedded JPEG"
        reference = embedded.patch(result["full"], box)
        if reference is None:
            return  # A smaller in-camera JPEG cannot verify native resolution.
    else:
        return
    if reference is None:
        if not paired:
            raise ValueError(f"{kind} display size changed at native detail")
        result["companionDimensionsDiffer"] = True
        result["metalComparison"] = "different companion dimensions"
        if embedded is None:
            return
        # The smaller companion remains the whole-frame oracle. The camera
        # JPEG inside this RAW is authoritative for the embedded delivery.
        reference = embedded.patch(result["full"], box)
        if reference is None:
            return
        paired = False
        kind = "embedded JPEG"
    if reference.size != actual.size:
        raise ValueError(f"{kind} region dimensions differ from Metal readback")
    mae = ImageStat.Stat(ImageChops.difference(actual, reference)).mean
    label = "paired " if paired else "primary "
    result.update(
        metalComparison=kind if kind.startswith("embedded ") else label + kind,
        metalMAE=mae,
        metalLumaEdge=edge_energy(actual),
        referenceLumaEdge=edge_energy(reference),
    )
    # Paired images can differ in lens correction, demosaicing and sharpening.
    # Keep that comparison diagnostic, with the normal whole-frame gate.
    if not paired and max(mae) > 3:
        result["errors"].append(f"native {kind} RGB MAE {max(mae):.2f} > 3")
    # Smooth PQ previews can pass the RGB gate even after a 4x enlargement.
    if not paired and lost_detail(result["metalLumaEdge"], result["referenceLumaEdge"]):
        result["errors"].append(f"native {kind} lost more than 25% of reference luma detail")
