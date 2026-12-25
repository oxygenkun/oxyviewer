"""Propose same-model repetitions from a complete, reviewed --full baseline."""

import argparse
import csv
import json
import sys
from collections import defaultdict
from pathlib import Path

from fetch import LIMITATIONS, REGIONAL_PAIRS, filename, select


def profile(result, row, tags, full):
    # Group by the observable outputs of the stages being exercised.
    # Different failure classes must keep separate reproducers.
    fields = [
        "make",
        "model",
        "orientation",
        "rotation",
        "encoding",
        "cameraCrop",
        "reference",
        "referenceSize",
        "thumbnail",
        "preview",
    ]
    if full:
        fields.extend(("full", "tiles", "mode"))
    audit = [
        "Software",
        "review",
        "container",
        "ImageWidth",
        "ImageHeight",
        "ExifImageWidth",
        "ExifImageHeight",
        "ProfileDescription",
        "YCbCrSubSampling",
        "BitDepth",
    ]
    if full:
        audit.extend(
            (
                "compression",
                "nefCompression",
                "dngVersion",
                "RecordMode",
                "ImageQuality",
                "Quality",
                "RawFormat",
                "RawImageBitsPerPixel",
            )
        )
    capture = result.get("capture") or {}
    errors = set()
    for error in result["errors"]:
        if not full and error.startswith(("full ", "preview to full ", "native ")):
            continue
        errors.add(error.split(" RGB MAE ")[0] + " RGB MAE" if " RGB MAE " in error else error)
    delivery = tuple(s.split(" fallback=")[0] for s in result.get("delivery", [])) if full else ()
    return (
        Path(result["file"]).suffix.upper(),
        json.dumps([result.get(k) for k in fields], sort_keys=True),
        tuple(tags[k] for k in audit),
        tuple(sorted(k for k, v in capture.items() if v is not None)),
        capture.get("chromaSubsampling"),
        row.get("remark") if full else None,
        delivery,
        tuple(sorted(errors)),
    )


def plan(results, catalog, tags, protected, full):
    groups = defaultdict(list)
    for name, row in catalog.items():
        r = results[name]
        if (
            r.get("sha256") != row["sha256"]
            or tags[name]["sha256"] != row["sha256"]
            or "ms" not in r
            or (full and "delivery" not in r)
        ):
            raise ValueError(f"Expected verified probe for {name}")
        if name not in REGIONAL_PAIRS:
            groups[profile(r, row, tags[name], full)].append(name)
    repeats = {}
    for group in groups.values():
        if len(group) < 2:
            continue

        # Keep the slowest example as well as pinned pairs, special cases
        # and budget violations. Do not remove cases on future runs unless
        # a reviewed CSV explicitly lists them.
        def cost(name):
            return sum(
                ms for stage, ms in results[name]["ms"][0].items() if full or stage != "full"
            )

        keep = max(group, key=cost)
        for name in group:
            if name != keep and name not in protected:
                repeats[name] = keep
    return repeats


def complete(report, catalog):
    rows = [r for r in report["results"] if r.get("sha256")]
    results = {r["file"]: r for r in rows}
    if report["missing"] or results.keys() != catalog.keys() or len(rows) != len(catalog):
        raise ValueError("A complete manifest run with no duplicate cases is required")
    return results


def repetitions(base, report, provenance):
    catalog = {filename(r).name: r for r in select("all")}
    results = complete(report, catalog)
    previews = complete(base, catalog)
    tags = {r["file"]: r for r in provenance}
    if tags.keys() != catalog.keys() or len(tags) != len(provenance):
        raise ValueError("Need provenance for each input")
    protected = set(LIMITATIONS) | set(REGIONAL_PAIRS.values())
    for scope in ("smoke", "regression", "window", "directions", "pairs"):
        protected.update(filename(r).name for r in select(scope))
    protected.update(r["file"] for r in [*previews.values(), *results.values()] if r["overBudget"])
    preview = plan(previews, catalog, tags, protected, False)
    detail = plan(results, catalog, tags, protected, True)
    for name in sorted(preview.keys() | detail.keys()):
        yield name, preview.get(name, ""), detail.get(name, "")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("base", type=Path)
    parser.add_argument("full", type=Path)
    parser.add_argument("provenance", type=Path)
    args = parser.parse_args()
    with args.provenance.open() as stream:
        records = list(
            repetitions(
                json.loads(args.base.read_text()),
                json.loads(args.full.read_text()),
                list(csv.DictReader(stream)),
            )
        )
    writer = csv.writer(sys.stdout, lineterminator="\n")
    writer.writerow(("omit", "preview", "full"))
    writer.writerows(records)
