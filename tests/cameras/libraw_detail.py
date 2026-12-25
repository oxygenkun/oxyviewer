"""Check native fallback pixels using a separate LibRaw build and ExifTool framing."""

import native_detail
from fetch import rows
from PIL import Image, ImageChops, ImageStat

# RawPy's visible grid can start below the sensor origin. Pin both the
# decoded size and the margins before translating any camera crop.
GRIDS = {
    row["file"]: tuple(int(row[key]) for key in ("width", "height", "leftMargin", "topMargin"))
    for row in rows("libraw.csv")
}


def integers(tags, key, count):
    parts = str(tags.get(key, "")).split()
    if len(parts) != count or not all(part.isdecimal() for part in parts):
        raise ValueError(f"Invalid {key} for LibRaw comparison")
    return tuple(map(int, parts))


def native_box(suffix, tags, grid, full):
    if tags.get("Orientation") != 1:
        raise ValueError("Expected upright LibRaw reference")
    if suffix == ".NEF":
        x, y, width, height = integers(tags, "CropArea", 4)
    elif suffix == ".RAF":
        y, x = integers(tags, "RawImageCropTopLeft", 2)
        width, height = integers(tags, "RawImageCroppedSize", 2)
    elif suffix == ".ARQ":
        x, y = integers(tags, "DefaultCropOrigin", 2)
        width, height = integers(tags, "DefaultCropSize", 2)
    else:
        raise ValueError("Unknown LibRaw reference crop")
    w, h, left, top = grid
    x -= left
    y -= top
    if tuple(full) != (width, height) or not (0 <= x < x + width <= w and 0 <= y < y + height <= h):
        raise ValueError("LibRaw crop does not match the native display")
    return x, y, x + width, y + height


def compare_pixels(directory, result, image, bounds):
    actual = native_detail.readback(result, directory)
    box = native_detail.stored_box(image.size, result["full"], result["metalRegion"], 1, bounds)
    if box is None:
        raise ValueError("LibRaw grid cannot provide a native patch")
    patch = image.crop(box)
    expected = image.resize((32, 32), Image.Resampling.BOX, box=bounds)
    with Image.open(directory / "full.png") as full:
        if full.size != expected.size:
            raise ValueError("Invalid full-frame sample size")
        frame = full.convert("RGB")
    result.update(
        librawMetalBox=box,
        librawLumaEdge=native_detail.edge_energy(patch),
        metalLumaEdge=native_detail.edge_energy(actual),
    )
    if native_detail.lost_detail(result["metalLumaEdge"], result["librawLumaEdge"]):
        result["errors"].append("native LibRaw lost more than 25% of reference luma detail")
    for stage, sample, reference in (("full", frame, expected), ("metal", actual, patch)):
        mae = ImageStat.Stat(ImageChops.difference(sample, reference)).mean
        result[stage + "LibrawMAE"] = mae
        if max(mae) > 3:
            result["errors"].append(f"{stage} LibRaw RGB MAE {max(mae):.2f} > 3")


def compare(path, directory, result, tags):
    """Only called for verified entries in libraw.csv. Preserve the camera and system verdicts."""
    import rawpy

    if not any(
        line.startswith('full_backend=Some("LibRawDevelopment")')
        for line in result.get("delivery", [])
    ):
        raise ValueError("Expected LibRaw full delivery")
    grid = GRIDS[path.name]
    bounds = native_box(path.suffix.upper(), tags, grid, result["full"])
    result.update(
        librawGrid=grid,
        librawCrop=bounds,
        librawReference=f"rawpy {rawpy.__version__} / LibRaw {'.'.join(map(str, rawpy.libraw_version))}",
    )
    try:
        with rawpy.imread(str(path)) as raw:
            size = raw.sizes
            if (
                (size.width, size.height, size.left_margin, size.top_margin) != grid
                or size.flip != 0
                or size.pixel_aspect != 1
            ):
                raise ValueError("Unexpected LibRaw reference grid or orientation")
            pixels = raw.postprocess(
                use_camera_wb=True,
                output_bps=8,
                output_color=rawpy.ColorSpace.sRGB,
                gamma=(2.4, 12.92),
                user_flip=0,
                demosaic_algorithm=rawpy.DemosaicAlgorithm.AHD,
                four_color_rgb=True,
            )
    except rawpy.LibRawError as error:
        raise ValueError(f"LibRaw development failed: {error}") from error
    if pixels.shape != (grid[1], grid[0], 3) or pixels.dtype != "uint8":
        raise ValueError("Unexpected LibRaw RGB output")
    compare_pixels(directory, result, Image.fromarray(pixels), bounds)
