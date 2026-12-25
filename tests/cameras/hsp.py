"""Panasonic HSP. FFmpeg is the primary oracle. ColorSync only diagnoses mapping."""

import json
import subprocess
import tempfile
from contextlib import contextmanager
from pathlib import Path
from struct import pack, unpack_from

from PIL import Image, ImageOps
from reference_region import output_filter


def payload(path, tags):
    offset, length, size = (tags.get(f"Exif_0x900{i}") for i in (1, 2, 5))
    if (
        not all(type(n) is int and n > 0 for n in (offset, length, size))
        or length != 65536
        or size > 64 * 1024**2
        or offset + length + size != path.stat().st_size
    ):
        raise ValueError("Invalid HSP primary extent")
    with path.open("rb") as stream:
        stream.seek(offset + length)
        data = stream.read(size)
    if len(data) != size:
        raise ValueError("Truncated HSP primary")
    return data


def _signal(data):
    # ffprobe reads the coded dimensions and color properties from the SPS.
    probe = subprocess.check_output(
        ["ffprobe", "-v", "error", "-f", "hevc", "-show_streams", "-of", "json", "pipe:0"],
        input=data,
        timeout=30,
    )
    document = json.loads(probe)
    streams = document.get("streams") if isinstance(document, dict) else None
    if not isinstance(streams, list) or len(streams) != 1 or not isinstance(streams[0], dict):
        raise ValueError("Expected one HSP HEVC stream")
    video = streams[0]
    expected = {
        "codec_name": "hevc",
        "profile": "Main 10",
        "sample_aspect_ratio": "1:1",
        "pix_fmt": "yuv420p10le",
        "color_range": "tv",
        "color_space": "bt2020nc",
        "color_transfer": "arib-std-b67",
        "color_primaries": "bt2020",
    }
    if any(video.get(k) != v for k, v in expected.items()):
        raise ValueError("Unexpected Panasonic HLG stream properties")
    size = video.get("width"), video.get("height")
    if not all(type(n) is int and 0 < n <= 8192 for n in size):
        raise ValueError("HSP dimensions out of range")
    if (video.get("coded_width"), video.get("coded_height")) != size:
        raise ValueError("Unexpected HSP conformance crop")
    return size


def reference(path, tags, *, region=None):
    data = payload(path, tags)
    size = _signal(data)
    orientation = tags.get("Orientation", 1)
    rotation = {1: 0, 8: 1, 3: 2, 6: 3}.get(orientation)
    display, output, operation = output_filter(size, rotation, region)
    # Tone mapping precedes the area reduction. Compare against sRGB,
    # independently of the camera's separate SDR JPEG used for previews.
    pixels = subprocess.check_output(
        [
            "ffmpeg",
            "-nostdin",
            "-v",
            "error",
            "-threads",
            "2",
            "-f",
            "hevc",
            "-i",
            "pipe:0",
            "-frames:v",
            "1",
            "-vf",
            (
                "scale=out_primaries=1:out_transfer=13:out_range=full:intent=perceptual,"
                f"format=rgb24,{operation}"
            ),
            "-f",
            "rawvideo",
            "pipe:1",
        ],
        input=data,
        timeout=60,
    )
    if len(pixels) != output[0] * output[1] * 3:
        raise ValueError("Unexpected HSP reference buffer")
    image = Image.frombytes("RGB", output, pixels)
    if region is None:
        image = image.rotate(90 * rotation)
    return display, image


def _camera_size(path, tags):
    """Check ExifTool's private extent against IFD0 and the camera's size block."""
    if (
        path.suffix.upper() != ".HSP"
        or tags.get("Make") != "Panasonic"
        or tags.get("Compression") != 51176
        or type(tags.get("Orientation")) is not int
        or tags["Orientation"] not in (1, 3, 6, 8)
    ):
        raise ValueError("Expected a Panasonic HSP with a supported orientation")
    with path.open("rb") as stream:
        header = stream.read(65536)
        if len(header) < 8 or not header.startswith(b"II*\0"):
            raise ValueError("Expected little-endian HSP TIFF")
        start = unpack_from("<I", header, 4)[0]
        if not 8 <= start <= len(header) - 2:
            raise ValueError("Invalid HSP IFD0")
        count = unpack_from("<H", header, start)[0]
        end = start + 2 + count * 12
        if end + 4 > len(header) or end + 4 > tags["Exif_0x9001"]:
            raise ValueError("Invalid HSP directory extent")
        entries = {}
        for offset in range(start + 2, end, 12):
            tag, kind, number, value = unpack_from("<HHII", header, offset)
            if tag in entries:
                raise ValueError("Duplicate HSP directory entry")
            entries[tag] = (kind, number, value)
        required = {
            0x103: (3, 1, 51176),
            0x112: (3, 1, tags["Orientation"]),
            0x111: (4, 1, tags["Exif_0x9001"] + 65536),
            **{0x9000 + i: (4, 1, tags[f"Exif_0x900{i}"]) for i in (1, 2, 5)},
        }
        kind, length, make = entries.get(0x10F, (0, 0, 0))
        if (
            not required.items() <= entries.items()
            or (kind, length) != (2, 10)
            or header[make : make + length] != b"Panasonic\0"
        ):
            raise ValueError("HSP directory disagrees with ExifTool")
        stream.seek(tags["Exif_0x9001"])
        dimensions = stream.read(12)
    if len(dimensions) != 12 or dimensions[:4] != pack(">I", 1):
        raise ValueError("Invalid HSP size block")
    return unpack_from(">II", dimensions, 4)


def _heif(data, size):
    """Rewrap one probed Main 10 access unit without altering its samples."""
    units = data.split(b"\0\0\0\1", 133)
    if len(units) not in range(6, 134) or any(b"\0\0\1" in unit for unit in units):
        raise ValueError("Unexpected HSP Annex B layout")
    prefix, aud, vps, sps, pps, *picture = units
    tier = sps[3:].replace(b"\0\0\3", b"\0\0")[:12]
    if (
        prefix
        or aud != b"\x46\x01\x10"
        or not vps.startswith(b"\x40\x01\x0c\x01\xff\xff")
        or not sps.startswith(b"\x42\x01\x01")
        or not pps.startswith(b"\x44\x01")
        or len(pps) < 3
        or pps[2] & 0xC0 != 0xC0
        or max(map(len, (vps, sps, pps))) > 4096
        or len(tier) != 12
        or tier[0] & 31 != 2
        or vps[6:].replace(b"\0\0\3", b"\0\0")[:12] != tier
    ):
        raise ValueError("Invalid HSP HEVC parameter sets")
    started = False
    for unit in picture:
        if len(unit) < 4:
            raise ValueError("Short HSP picture unit")
        if not started and unit[:2] == b"\x4e\x01":
            continue
        if unit[:2] != b"\x28\x01" or bool(unit[2] & 128) == started or not unit[2] & 32:
            raise ValueError("Expected a single HSP IDR picture")
        started = True
    if not started:
        raise ValueError("Missing HSP IDR")
    config = b"\x01" + tier + bytes.fromhex("f000fcfdfafa00000f03")
    for unit in (vps, sps, pps):
        config += pack(">BHH", 128 | (unit[0] >> 1), 1, len(unit)) + unit
    image = b"".join(pack(">I", len(unit)) + unit for unit in picture)

    def box(kind, content):
        return pack(">I4s", 8 + len(content), kind) + content

    ftyp = box(b"ftyp", b"heix" + bytes(4) + b"mif1heix")
    hdlr = box(b"hdlr", bytes(8) + b"pict" + bytes(13))
    pitm = box(b"pitm", pack(">IH", 0, 1))
    infe = box(b"infe", pack(">IHH", 2 << 24, 1, 0) + b"hvc1\0")
    iinf = box(b"iinf", pack(">IH", 0, 1) + infe)
    props = box(b"ispe", pack(">III", 0, *size)) + box(b"hvcC", config)
    props += box(b"colr", b"nclx" + pack(">HHHB", 9, 18, 9, 0))
    props += box(b"pixi", bytes([0, 0, 0, 0, 3, 10, 10, 10]))
    ipma = box(b"ipma", pack(">IIHB4B", 0, 1, 1, 4, 1, 0x82, 3, 4))
    iprp = box(b"iprp", box(b"ipco", props) + ipma)

    def header(offset):
        location = pack(">IHHHHHII", 0, 0x4400, 1, 1, 0, 1, offset, len(image))
        return ftyp + box(b"meta", bytes(4) + hdlr + pitm + iinf + box(b"iloc", location) + iprp)

    return header(len(header(0)) + 8) + box(b"mdat", image)


@contextmanager
def colorsync_source(path, tags):
    """Diagnostic only. Use the system's HLG-to-sRGB mapping on the primary."""
    data = payload(path, tags)
    size = _camera_size(path, tags)
    if size != _signal(data):
        raise ValueError("HSP coded size differs from the camera size")
    with tempfile.TemporaryDirectory() as tmp:
        source = Path(tmp) / "primary.heic"
        source.write_bytes(_heif(data, size))
        yield source, size


def colorsync_sample(source, size, orientation):
    with tempfile.TemporaryDirectory() as tmp:
        output = Path(tmp) / "reference.png"
        subprocess.run(
            [
                "sips",
                "-s",
                "format",
                "png",
                "--matchTo",
                "/System/Library/ColorSync/Profiles/sRGB Profile.icc",
                "-Z",
                "1024",
                source,
                "--out",
                output,
            ],
            stdout=subprocess.DEVNULL,
            check=True,
            timeout=60,
        )
        with Image.open(output) as image:
            if (
                image.format != "PNG"
                or image.mode != "RGB"
                or image.width != 1024
                or abs(image.height * size[0] - image.width * size[1]) > size[0]
            ):
                raise ValueError("Unexpected HSP ColorSync image")
            sample = image.resize((32, 32), Image.Resampling.BOX)
    sample.getexif()[274] = orientation
    return ImageOps.exif_transpose(sample)
