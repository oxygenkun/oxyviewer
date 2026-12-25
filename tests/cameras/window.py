"""Verify pinned camera framing during consecutive selections in one real GPUI window."""

import argparse
import json
import math
import os
import plistlib
import subprocess
import sys
import tempfile
from pathlib import Path

from check import HDR, HDR_PREVIEW, aspect_matches, binary_digest
from fetch import HEIF, HERE, ROOT, filename, rows, select, verify


def check_sequence(cases, measurements, enforce_budgets=False):
    errors = []
    expected = list(range(1, len(cases) + 1))
    for key in ("sample", "full", "metadata"):
        observed = [m[key] for m in measurements if key in m]
        if observed != expected:
            errors.append(f"{key} selection order {observed} vs {expected}")
    full_times = {m["full"]: m["full_proxy_ms"] for m in measurements if "full" in m}
    for m in measurements:
        if "sample" not in m and "full" not in m:
            continue
        preview = "sample" in m
        index = m["sample" if preview else "full"]
        if index not in expected:
            continue
        case = cases[index - 1]
        name = case["file"]
        size = int(case["width"]), int(case["height"])
        pixels = tuple(map(int, m["pixels"].split("x")))
        if preview:
            if name in HDR and pixels != HDR_PREVIEW:
                errors.append(f"{name} preview {pixels} vs active area {HDR_PREVIEW}")
            elif not aspect_matches(pixels, size):
                errors.append(f"{name} preview aspect {pixels} vs {size}")
            # A parallel HEIF selection can present a provisional thumbnail.
            # Require the real full surface inside the preview deadline;
            # a placeholder alone must never satisfy the latency check.
            elif max(pixels) < 1024 and not (
                Path(name).suffix.upper() in HEIF
                and max(pixels) == 512
                and max(size) >= 1024
                and 0 < full_times.get(index, math.inf) < 800
            ):
                errors.append(f"{name} unexpected preview {pixels} for {size}")
        elif math.prod(size) > 64 * 1024 * 1024:
            region = tuple(map(int, m.get("region", "0x0").split("x")))
            if (
                pixels != size
                or m.get("paged") != "true"
                or len(region) != 2
                or min(region) <= 0
                or max(region) > 4096
                or m["bytes"] != math.prod(region) * 4
                or m["tiles"] != math.prod(math.ceil(x / 1024) for x in region)
            ):
                errors.append(f"{name} invalid native viewport {region} for {size}")
        elif pixels != size or m["tiles"] <= 0 or m["bytes"] != math.prod(size) * 4:
            errors.append(f"{name} incomplete full frame {pixels} for {size}")
        key = "frame_proxy_ms" if preview else "full_proxy_ms"
        if not math.isfinite(m[key]) or m[key] < 0:
            errors.append(f"{name} invalid {key}")
        elif preview and enforce_budgets and m[key] >= 800:
            errors.append(f"{name} first frame {m[key]} ms exceeds budget")
    return errors


def check_memory(sample, limit_mib):
    """Time -l reports peak RSS for the whole GPUI process on macOS."""
    peak = sample.get("peakRss")
    if type(peak) is not int or peak <= 0:
        return ["Missing process peak RSS"]
    if peak > limit_mib * 1024**2:
        return [f"Peak RSS {peak / 1024**2:.1f} MiB exceeds {limit_mib} MiB"]
    return []


def display_locked():
    """A confirmed lock suppresses macOS window frame callbacks."""
    if sys.platform != "darwin":
        return False
    try:
        info = plistlib.loads(
            subprocess.check_output(
                ["/usr/sbin/ioreg", "-n", "Root", "-d1", "-a"], stderr=subprocess.DEVNULL, timeout=3
            )
        )
    except (OSError, subprocess.SubprocessError, plistlib.InvalidFileException):
        return False
    if not isinstance(info, dict) or not isinstance(info.get("IOConsoleUsers"), list):
        return False
    return any(
        isinstance(user, dict)
        and user.get("kCGSSessionOnConsoleKey") is True
        and user.get("CGSSessionScreenIsLocked") is True
        for user in info["IOConsoleUsers"]
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--reverse", action="store_true")
    parser.add_argument("--enforce-budgets", action="store_true")
    parser.add_argument("--rss-mib", type=int, help="Check peak process RSS in MiB on macOS")
    args = parser.parse_args()
    if args.rss_mib is not None and args.rss_mib <= 0:
        parser.error("RSS limit must be positive")
    if display_locked():
        raise SystemExit("macOS display is locked. Unlock it to run the window check.")
    build = binary_digest()
    cases = rows("window.csv")
    files = []
    for row in select("window"):
        path = filename(row)
        verify(path, row)
        files.append(path)
    if args.reverse:
        cases.reverse()
        files.reverse()
    # Reuse the perf runner's timeout, input-open counts, lease drain and shutdown checks.
    with tempfile.TemporaryDirectory() as tmp:
        subprocess.run(
            ["node", HERE.parent / "perf/gpui-perf.mjs", "full", "1", *files],
            env={**os.environ, "OXY_GPUI_REPORT_DIR": tmp},
            check=True,
        )
        report = json.loads((Path(tmp) / "gpui-full.json").read_text())
    errors = check_sequence(cases, report["samples"][0]["measurements"], args.enforce_budgets)
    if args.rss_mib is not None:
        errors.extend(check_memory(report["samples"][0], args.rss_mib))
        report["rssLimitMiB"] = args.rss_mib
    if binary_digest() != build:
        raise SystemExit("Release binary changed during window measurement")
    report["binarySha256"] = build
    report["errors"] = errors
    output = ROOT / ("window-reverse.json" if args.reverse else "window.json")
    output.write_text(json.dumps(report, indent=2) + "\n")
    print(output)
    if errors:
        raise SystemExit("\n".join(errors))


if __name__ == "__main__":
    main()
