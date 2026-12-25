"""Render camera SDR HEIF independently of Pillow and ImageIO."""

import json
import re
import subprocess

from PIL import Image
from reference_region import output_filter

COLOR = {
    "VideoFullRangeFlag": 0,
    "ColorPrimaries": 1,
    "TransferCharacteristics": 13,
    "MatrixCoefficients": 5,
}


def limited(tags):
    return "SHIF" in tags.get("CompatibleBrands", []) and all(
        tags.get(key) == value for key, value in COLOR.items()
    )


def lumix(tags):
    return (
        tags.get("Make") == "Panasonic"
        and tags.get("Model") == "DC-S1RM2"
        and tags.get("ColorSpace") == 1
        and "heix" in tags.get("CompatibleBrands", [])
        and all(tags.get(k) == value for k, value in COLOR.items())
    )


def layout(grid):
    """Validate the primary grid before constructing a numeric FFmpeg filter."""
    count = grid["nb_tiles"]
    tiles = grid["subcomponents"]
    w, h = grid["width"], grid["height"]
    cw, ch = grid["coded_width"], grid["coded_height"]
    if (
        not all(type(n) is int and 0 < n <= 16384 for n in (count, w, h, cw, ch))
        or not 2 <= count == len(tiles) <= 32
        or w > cw
        or h > ch
        or cw * ch > 64 * 1024**2
        or grid["horizontal_offset"] != 0
        or grid["vertical_offset"] != 0
    ):
        raise ValueError("Unsupported Sony HEIF grid")
    streams, offsets = [], []
    for tile in tiles:
        index = tile["stream_index"]
        x, y = tile["tile_horizontal_offset"], tile["tile_vertical_offset"]
        if not (
            type(index) is int
            and 0 <= index < 64
            and type(x) is int
            and type(y) is int
            and 0 <= x < cw
            and 0 <= y < ch
        ):
            raise ValueError("Invalid Sony tile")
        streams.append(f"[0:{index}]")
        offsets.append(f"{x}_{y}")
    if len(set(streams)) != count or len(set(offsets)) != count:
        raise ValueError("Duplicate Sony tile")
    stack = "".join(streams) + f"xstack=inputs={count}:layout=" + "|".join(offsets)
    return (w, h), stack + f",crop={w}:{h}:0:0"


def lumix_primary(path, tags, probe):
    # The container can say limited range while the HEVC VUI and the
    # camera's own SDR preview both indicate full range. Only override the
    # container for one primary, with unambiguous full-range VUI evidence.
    streams = [s for s in probe["streams"] if s.get("codec_name") == "hevc"]
    if len(streams) != 1 or probe.get("stream_groups") or not lumix(tags):
        raise ValueError("Unexpected LUMIX primary")
    stream = streams[0]
    size = tags.get("PanasonicImageWidth"), tags.get("PanasonicImageHeight")
    if (
        stream.get("index") != 0
        or stream.get("pix_fmt") != "yuv420p10le"
        or stream.get("color_range") != "tv"
        or size != (stream.get("width"), stream.get("height"))
        or not all(type(n) is int and 0 < n <= 16384 for n in size)
        or size[0] * size[1] > 64 * 1024**2
    ):
        raise ValueError("Unexpected LUMIX dimensions or signal")
    trace = subprocess.run(
        [
            "ffmpeg",
            "-nostdin",
            "-hide_banner",
            "-i",
            path,
            "-map",
            "0:0",
            "-c:v",
            "copy",
            "-bsf:v",
            "trace_headers",
            "-frames:v",
            "1",
            "-f",
            "null",
            "-",
        ],
        check=True,
        capture_output=True,
        text=True,
        timeout=30,
    ).stderr
    verify_vui(trace)
    return size


def verify_vui(trace):
    for key, expected in (
        ("video_full_range_flag", 1),
        ("colour_primaries", 1),
        ("transfer_characteristics", 13),
        ("matrix_coefficients", 5),
    ):
        values = re.findall(rf"\b{key}\s+[01]+\s*=\s*(\d+)\s*$", trace, re.MULTILINE)
        if values != [str(expected)]:
            raise ValueError(f"Missing, ambiguous or conflicting HEVC {key}")


def reference(path, tags, *, region=None):
    if lumix(tags):
        probe = json.loads(
            subprocess.check_output(
                [
                    "ffprobe",
                    "-v",
                    "error",
                    "-show_stream_groups",
                    "-show_streams",
                    "-show_entries",
                    "stream=index,codec_name,width,height,color_range,pix_fmt:stream_group=index",
                    "-of",
                    "json",
                    path,
                ],
                timeout=30,
            )
        )
        size = lumix_primary(path, tags, probe)
        return render(path, size, "[0:0]", "full", tags.get("Rotation"), region)
    if not limited(tags):
        raise ValueError("Unexpected SHIF color")

    groups = json.loads(
        subprocess.check_output(
            [
                "ffprobe",
                "-v",
                "error",
                "-show_stream_groups",
                "-show_entries",
                "stream_group=index,id",
                "-of",
                "json",
                path,
            ],
            timeout=30,
        )
    )
    try:
        (group,) = groups["stream_groups"]
        (grid,) = group["components"]
        size, stack = layout(grid)
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError(f"Unsupported Sony HEIF grid: {error}") from error
    return render(path, size, stack + ",", "limited", tags.get("Rotation"), region)


def render(path, size, source, signal_range, rotation, region=None):
    display, output, operation = output_filter(size, rotation, region)
    pixels = subprocess.check_output(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-noautorotate",
            "-threads",
            "2",
            "-i",
            path,
            "-filter_complex",
            source + f"scale=in_range={signal_range}:out_range=full:in_color_matrix=bt601,"
            f"format=rgb24,{operation}[out]",
            "-map",
            "[out]",
            "-frames:v",
            "1",
            "-f",
            "rawvideo",
            "pipe:1",
        ],
        timeout=60,
    )
    if len(pixels) != output[0] * output[1] * 3:
        raise ValueError("Unexpected HEIF reference buffer")
    image = Image.frombytes("RGB", output, pixels)
    if region is None:
        image = image.rotate(90 * rotation)
    label = "SHIF limited" if signal_range == "limited" else "LUMIX VUI full"
    return f"FFmpeg {label} BT.601 to sRGB", display, image
