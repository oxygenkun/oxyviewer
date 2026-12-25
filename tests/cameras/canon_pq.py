"""Independent HDR-PQ references for Canon CR3 previews and native grid regions.

The embedded HEVC stream is not a JPEG. Preserve its samples, codec config
and colour information in a temporary HEIF container for ColorSync.
See https://github.com/lclevy/canon_cr3/blob/master/heif.md
"""

import base64
import json
import struct
import subprocess
from struct import pack, unpack_from

from PIL import Image


def properties(data):
    boxes = {}
    while data:
        if len(data) < 8:
            raise ValueError("Short Canon preview box")
        size, kind = unpack_from(">I4s", data)
        if not 8 <= size <= len(data) or kind in boxes:
            raise ValueError("Invalid Canon preview box")
        boxes[kind] = data[8:size]
        data = data[size:]
    return boxes


def box(kind, payload):
    return pack(">I4s", len(payload) + 8, kind) + payload


def preview(data):
    # The outer PRVW header gives the active rectangle. CISZ includes
    # padding on the right and bottom, e.g. 1664x1080 for 1620x1080.
    start = data.find(b"PRVW")
    if start < 4 or start + 20 > len(data):
        raise ValueError("Missing Canon HDR preview")
    size, _, version, codec, width, height, _, length = unpack_from(">I4sIHHHHI", data, start - 4)
    end = start - 4 + size
    if version != 0x01000000 or codec != 2 or size != length + 24 or end > len(data):
        raise ValueError("Unsupported Canon HDR preview header")
    props = properties(data[start + 20 : end])
    if not {b"CISZ", b"hvcC", b"colr", b"pixi", b"IMGD"} <= props.keys():
        raise ValueError("Incomplete Canon preview")
    dimensions = props[b"CISZ"]
    if len(dimensions) != 12 or dimensions[:4] != bytes(4):
        raise ValueError("Invalid Canon coded size")
    coded = unpack_from(">II", dimensions, 4)
    if not (0 < width <= coded[0] <= 4096 and 0 < height <= coded[1] <= 4096):
        raise ValueError("Invalid Canon active area")
    image = props[b"IMGD"]
    if len(image) <= 4 or int.from_bytes(image[:4], "big") != len(image) - 4:
        raise ValueError("Invalid Canon HEVC data length")
    if not props[b"colr"].startswith(b"nclx\x00\x09\x00\x10\x00\x09"):
        raise ValueError("Expected BT.2020 PQ preview")
    return heif_item(props, image[4:]), coded, (width, height)


def heif_item(props, payload):
    # One hvc1 item. Its four properties are ispe, mandatory hvcC, colr
    # and pixi. There is no orientation transform in the temporary HEIF.
    zero = bytes(4)
    ftyp = box(b"ftyp", b"heix" + zero + b"mif1heix")
    hdlr = box(b"hdlr", zero + zero + b"pict" + bytes(13))
    pitm = box(b"pitm", pack(">IH", 0, 1))
    infe = box(b"infe", pack(">IHH", 2 << 24, 1, 0) + b"hvc1\0")
    iinf = box(b"iinf", pack(">IH", 0, 1) + infe)
    info = box(b"ispe", props[b"CISZ"])
    info += b"".join(box(key, props[key]) for key in (b"hvcC", b"colr", b"pixi"))
    ipma = box(b"ipma", pack(">IIHB4B", 0, 1, 1, 4, 1, 0x82, 3, 4))
    iprp = box(b"iprp", box(b"ipco", info) + ipma)

    def header(offset):
        location = pack(">IHHHHHII", 0, 0x4400, 1, 1, 0, 1, offset, len(payload))
        return ftyp + box(b"meta", zero + hdlr + pitm + iinf + box(b"iloc", location) + iprp)

    offset = len(header(0)) + 8
    return header(offset) + box(b"mdat", payload)


def camera_track(source):
    # Let ExifTool select and traverse Track1 independently of the app.
    # -U exposes the HEVC property box and the binary sample tables.
    fields = (
        "TrackID",
        "CompressorID",
        "ImageWidth",
        "ImageHeight",
        "Unknown_HEVC",
        "SampleToChunk",
        "SampleSizes",
        "ChunkOffset64",
    )
    args = ["exiftool", "-j", "-n", "-U", "-G1", "-b", "-MediaDataOffset", "-MediaDataSize"]
    args.extend(f"-Track1:{key}" for key in fields)
    meta = json.loads(subprocess.check_output([*args, source], timeout=30))[0]

    def binary(key):
        value = meta.get("Track1:" + key)
        if not isinstance(value, str) or not value.startswith("base64:") or len(value) > 16384:
            raise ValueError(f"Missing or invalid Canon {key}")
        return base64.b64decode(value[7:], validate=True)

    if (
        meta.get("Track1:TrackID") != 1
        or meta.get("Track1:CompressorID") != "CRAW"
        or binary("SampleToChunk") != pack(">5I", 0, 1, 1, 1, 1)
    ):
        raise ValueError("Expected a single Canon camera sample")
    offsets, sizes = binary("ChunkOffset64"), binary("SampleSizes")
    if (
        len(offsets) != 16
        or offsets[:8] != pack(">II", 0, 1)
        or len(sizes) != 16
        or sizes[:12] != pack(">III", 0, 0, 1)
    ):
        raise ValueError("Unexpected Canon camera sample table")
    start = int.from_bytes(offsets[8:], "big")
    size = int.from_bytes(sizes[12:], "big")
    media_size = meta.get("QuickTime:MediaDataSize")
    if (
        start != meta.get("QuickTime:MediaDataOffset")
        or type(media_size) is not int
        or not 0 < size <= min(media_size, 64 * 1024**2)
        or not 0 < start < start + media_size <= source.stat().st_size
    ):
        raise ValueError("Canon camera sample outside media data")
    data = binary("Unknown_HEVC")
    if data[:4] != pack(">I", 1):
        raise ValueError("Unsupported Canon HEVC version")
    props = properties(data[4:])
    frame = meta.get("Track1:ImageWidth"), meta.get("Track1:ImageHeight")
    return props, frame, start, size


def grid_layout(props, frame):
    if not {b"GRID", b"CISZ", b"hvcC", b"colr", b"pixi"} <= props.keys():
        raise ValueError("Incomplete Canon HEVC grid")
    if (
        props[b"colr"] != b"nclx\0\x09\0\x10\0\x09\x80"
        or props[b"pixi"] != bytes((0, 0, 0, 0, 3, 10, 10, 10))
        or not 23 <= len(props[b"hvcC"]) <= 4096
        # Profile 4, either tier. EOS-1D X III sets general_tier_flag (0x20).
        or props[b"hvcC"][:2] not in (b"\x01\x04", b"\x01\x24")
        or props[b"hvcC"][16:19] != b"\xfe\xfa\xfa"
    ):
        raise ValueError("Expected 10-bit PQ HEVC tiles")
    try:
        flags, count, pad, rows, cols, w, h = struct.unpack(">IIHBBHH", props[b"GRID"])
        reserved, tw, th = struct.unpack(">III", props[b"CISZ"])
    except struct.error as exc:
        raise ValueError("Invalid Canon HEVC dimensions") from exc
    # GRID stores counts minus one. Only the rightmost column and final
    # row may contain padding beyond the active dimensions of Track1.
    if (
        flags
        or pad
        or reserved
        or not 1 <= tw <= 4096
        or not 1 <= th <= 4096
        or not 1 <= count <= 64
        or count != (rows + 1) * (cols + 1)
        or tw * th * count > 64 * 1024**2
        or (w, h) != frame
        or (w - 1) // tw != cols
        or (h - 1) // th != rows
    ):
        raise ValueError("Inconsistent Canon grid and track dimensions")
    return tw, th, cols + 1, count


def native_patch(source, tags, full, box, directory):
    """Read a camera grid at 1:1, decoding only tiles that intersect the Metal region."""
    if tags.get("HDR-PQ") != 1 or tags.get("Orientation") != 1 or tags.get("Rotation", 0):
        raise ValueError("Expected an unrotated Canon PQ frame")
    props, frame, start, size = camera_track(source)
    tw, th, columns, count = grid_layout(props, frame)
    x, y, w, h = box
    if (
        tuple(full) != frame
        or any(type(n) is not int for n in box)
        or min(x, y) < 0
        or not 0 < w <= 512
        or not 0 < h <= 384
        or x + w > frame[0]
        or y + h > frame[1]
    ):
        raise ValueError("Invalid Canon native frame or region")
    patch = Image.new("RGB", (w, h))
    covered = 0
    heic, png = directory / "grid.heic", directory / "grid.png"
    with source.open("rb") as stream:
        stream.seek(start)
        for index in range(count):
            if stream.tell() + 4 > start + size:
                raise ValueError("Missing Canon tile length")
            length = int.from_bytes(stream.read(4), "big")
            if not 0 < length <= 8 * 1024**2 or stream.tell() + length > start + size:
                raise ValueError("Canon tile outside camera sample")
            left, top = index % columns * tw, index // columns * th
            x0, y0 = max(left, x), max(top, y)
            x1, y1 = min(left + tw, x + w), min(top + th, y + h)
            if x0 >= x1 or y0 >= y1:
                stream.seek(length, 1)
                continue
            heic.write_bytes(heif_item(props, stream.read(length)))
            subprocess.run(
                [
                    "sips",
                    "-s",
                    "format",
                    "png",
                    "--matchTo",
                    "/System/Library/ColorSync/Profiles/sRGB Profile.icc",
                    heic,
                    "--out",
                    png,
                ],
                check=True,
                stdout=subprocess.DEVNULL,
                timeout=30,
            )
            with Image.open(png) as tile:
                if tile.size != (tw, th) or tile.getexif().get(274, 1) != 1:
                    raise ValueError("Unexpected decoded Canon tile dimensions or orientation")
                pixels = tile.crop((x0 - left, y0 - top, x1 - left, y1 - top))
                patch.paste(pixels.convert("RGB"), (x0 - x, y0 - y))
            covered += (x1 - x0) * (y1 - y0)
        if stream.tell() != start + size or covered != w * h:
            raise ValueError("Incomplete Canon camera grid")
    return patch
