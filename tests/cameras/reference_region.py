"""Build an FFmpeg RGB filter for whole-image or native Metal comparisons."""


def output_filter(size, rotation, region):
    """Rotation counts counter-clockwise quarter turns from stored to displayed."""
    if type(rotation) is not int or rotation not in (0, 1, 2, 3):
        raise ValueError("Unexpected reference rotation")
    display = size[::-1] if rotation % 2 else size
    if region is None:
        output = (32, 32)
        operation = "scale=32:32:flags=area"
    else:
        x, y, w, h = region
        if (
            any(type(n) is not int for n in region)
            or min(x, y) < 0
            or not 0 < w <= 512
            or not 0 < h <= 384
            or x + w > display[0]
            or y + h > display[1]
        ):
            raise ValueError("Invalid reference display region")
        # Crop in the same displayed coordinates as the GPU after removing
        # coded padding, converting to RGB and applying the display rotation once.
        turn = ("", "transpose=cclock,", "hflip,vflip,", "transpose=clock,")[rotation]
        operation = turn + f"crop={w}:{h}:{x}:{y}"
        output = (w, h)
    return display, output, operation
