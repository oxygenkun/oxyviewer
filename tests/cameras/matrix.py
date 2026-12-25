"""Convert a check.py report into a filterable per-photo CSV on stdout."""

import argparse
import csv
import json
import math
import sys
from collections import defaultdict
from pathlib import Path

from fetch import (
    COMPATIBILITY,
    LIMITATIONS,
    filename,
    regional_model,
    replacements,
    rows,
    select,
)

PREVIEWS = replacements("previews")
DETAILS = replacements("representative")


def safe_row(row):
    # Filenames and EXIF strings can otherwise be interpreted as spreadsheet formulas.
    for key, value in row.items():
        if isinstance(value, str) and value.lstrip().startswith(("=", "+", "-", "@")):
            row[key] = "'" + value
    return row


def record(result):
    row = {
        key: result.get(key) for key in ("make", "model", "file", "mode", "orientation", "rotation")
    }
    row["report"] = result.get("report")
    row["systemDifferences"] = " | ".join(result.get("systemDifferences", []))
    row["systemMetalDifferences"] = " | ".join(result.get("systemMetalDifferences", []))
    row["systemMetalGrid"] = "x".join(map(str, result.get("systemMetalGrid", [])))
    row["systemMetalBox"] = " ".join(map(str, result.get("systemMetalBox", [])))
    row["librawReference"] = result.get("librawReference")
    for key in ("librawGrid", "librawCrop", "librawMetalBox"):
        row[key] = " ".join(map(str, result.get(key, [])))
    row["companionDimensionsDiffer"] = result.get("companionDimensionsDiffer")
    row["format"] = Path(result["file"]).suffix.upper().lstrip(".")
    pinned = bool(result.get("sha256"))
    row["compatibilityOnly"] = pinned and result["file"] in COMPATIBILITY
    row["limitation"] = LIMITATIONS.get(result["file"]) if pinned else None
    row["previewRepresentative"] = PREVIEWS.get(result["file"]) if pinned else None
    row["fullRepresentative"] = DETAILS.get(result["file"]) if pinned else None
    row["status"] = "failed" if result["errors"] else "passed"
    for key in ("cameraCrop", "referenceSize", "nativeSize", "thumbnail", "preview", "full"):
        row[key] = "x".join(map(str, result.get(key, [])))
    row["reference"] = result.get("reference")
    row["fullReference"] = result.get("fullReference")
    row["fullSystemReference"] = result.get("fullSystemReference")
    row["metalRegion"] = " ".join(map(str, result.get("metalRegion", [])))
    for key in (
        "metalComparison",
        "sourceMetalComparison",
        "sourceLumaEdge",
        "metalLumaEdge",
        "referenceLumaEdge",
        "systemMetalReference",
        "systemMetalLumaEdge",
        "librawLumaEdge",
    ):
        row[key] = result.get(key)
    for key in (
        "thumbnailMAE",
        "previewMAE",
        "fullMAE",
        "fullSystemMAE",
        "pillowVsFFmpegMAE",
        "metalMAE",
        "sourceMetalMAE",
        "systemMetalMAE",
        "fullLibrawMAE",
        "metalLibrawMAE",
    ):
        row[key + "Max"] = round(max(result[key]), 3) if key in result else None
    for label, attempt in zip(("first", "repeat"), result.get("ms", [{}, {}])):
        for stage in ("metadata", "thumbnail", "preview"):
            row[f"{label}.{stage}.ms"] = round(attempt[stage], 3) if stage in attempt else None
    if "ms" in result:
        row["previewReused"] = result["ms"][1].get("reused")
    else:
        row["previewReused"] = None
    # Backend telemetry is optional. Keep missing counters blank, including
    # cached hits. Readiness includes backend work and must not be added to it.
    for label, stage in zip(
        ("first", "repeat"), result.get("previewStages", [None, None]), strict=True
    ):
        stage = stage or {}
        media = stage.get("media") or {}
        prefix = f"{label}.preview."
        for key in ("readyMs", "pixelsMs"):
            row[prefix + key] = round(stage[key], 3) if key in stage else None
        for key in ("backend", "queueWaitMs", "sourceWaitMs", "decodeMs", "encodeMs", "totalMs"):
            row[prefix + key] = media.get(key)
    row["tiles"] = result.get("tiles")
    row["pages"] = result.get("pages")
    row["firstPageMs"] = result.get("firstPageMs")
    row["delivery"] = " | ".join(result.get("delivery", []))
    for field in ("identityMAE", "alternative", "alternativeMAE"):
        row[f"transition.{field}"] = result.get("transition", {}).get(field)
    row["first.full.ms"] = result.get("ms", [{}])[0].get("full")
    row["overBudget"] = " | ".join(result.get("overBudget", []))
    row["errors"] = " | ".join(result["errors"])
    row["sha256"] = result.get("sha256")
    return safe_row(row)


def family(ext):
    return {"JPEG": "JPG", "TIFF": "TIF", "HEIC": "HIF", "HEIF": "HIF"}.get(ext, ext)


def target_index(targets, exact=False):
    index = defaultdict(dict)
    for target in targets:
        brand, model, ext = target["brand"], target["model"], family(target["format"])
        name = model if exact else regional_model(brand, model, ext)
        index[brand, name, ext][model] = target
    return index


def models(results, targets, by_format=False, exact=False):
    """Keep missing combinations visible even for models without a single sample."""
    groups = defaultdict(list)
    sources = defaultdict(dict)
    for (brand, model, ext), evidence in target_index(targets, exact).items():
        key = brand, model, ext if by_format else ""
        sources[key][ext] = " ".join(sorted({t["source"] for t in evidence.values()}))
    for result in results:
        if not result.get("sha256") or not result.get("make") or not result.get("model"):
            continue
        ext = family(Path(result["file"]).suffix.upper()[1:])
        brand, model = result["make"].upper().split()[0], result["model"]
        name = model if exact else regional_model(brand, model, ext)
        key = brand, name, ext if by_format else ""
        groups[key].append(result)

    for key in sorted(groups.keys() | sources.keys()):
        brand, model, group = key
        cases = groups[key]
        formats = {Path(r["file"]).suffix.upper()[1:] for r in cases}
        observed = {
            family(Path(r["file"]).suffix.upper()[1:])
            for r in cases
            if r["file"] not in COMPATIBILITY
        }
        evidence = sources[key]
        missing = sorted(evidence.keys() - observed)
        row = {
            "brand": brand,
            "model": model,
            "observedModels": " | ".join(sorted({r["model"] for r in cases})),
            "photos": len(cases),
            "compatibilityOnly": sum(r["file"] in COMPATIBILITY for r in cases),
            "passed": sum(not r["errors"] for r in cases),
            "formats": " ".join(sorted(formats)),
            "missingTargets": " ".join(missing),
            "overBudget": sum(bool(r.get("overBudget")) for r in cases),
        }
        if by_format:
            row["family"] = group
        else:
            row["hasJpeg"] = "JPG" in observed
        for stage in ("thumbnail", "preview", "full"):
            row[f"{stage}.readbacks"] = sum(stage in r for r in cases)
        for key in ("orientation", "rotation"):
            row[key] = " ".join(sorted({str(r[key]) for r in cases if r.get(key) is not None}))
        for index, label in enumerate(("first", "repeat")):
            stages = ["metadata", "thumbnail", "preview"]
            if not index:
                stages.append("full")
            for stage in stages:
                times = sorted(
                    r["ms"][index][stage] for r in cases if "ms" in r and stage in r["ms"][index]
                )
                row[f"{label}.{stage}.p95.ms"] = (
                    round(times[math.ceil(0.95 * len(times)) - 1], 3) if times else None
                )
        row["failures"] = " | ".join(r["file"] for r in cases if r["errors"])
        row["targetSources"] = " | ".join(f"{ext} {evidence[ext]}" for ext in missing)
        yield safe_row(row)


def related_cases(results):
    """Related revisions offer partial test evidence but never fill a missing target."""
    pinned = {filename(r).name: r["sha256"] for r in select("all")}
    candidates = {r["file"]: r for r in results if r.get("sha256")}
    for rule in rows("related.csv"):
        name = rule["file"]
        case = candidates.get(name)
        if not case or not case.get("full"):
            continue
        if (
            name in COMPATIBILITY
            or case["sha256"] != pinned.get(name)
            or (case.get("make") or "").upper().split()[:1] != [rule["brand"]]
            or case.get("model") != rule["relatedModel"]
            or family(Path(name).suffix[1:].upper()) != rule["format"]
        ):
            raise ValueError(f"Related camera sample no longer matches the manifest: {name}")
        key = rule["brand"], rule["model"], rule["format"]
        yield key, (name, "failed" if case["errors"] else "passed", rule["source"])


def gaps(results, targets, exact=False):
    """List documented targets without a matching native sample in this run."""
    existing = {
        (row["brand"], row["model"], row["family"]): row
        for row in models(results, [], by_format=True, exact=exact)
    }
    related = dict(related_cases(results))
    for key, evidence in target_index(targets, exact).items():
        row = existing.get(key)
        if not row or row["photos"] == row["compatibilityOnly"]:
            brand, model, ext = key
            example, verdict, source = related.get(key, ("", "", ""))
            yield safe_row(
                {
                    "brand": brand,
                    "model": model,
                    "format": ext,
                    "targetModels": " | ".join(sorted(evidence)),
                    "output": " | ".join(
                        sorted({t.get("output", "capture") for t in evidence.values()})
                    ),
                    "compatibilityOnly": row["photos"] if row else 0,
                    "source": " | ".join(sorted({t["source"] for t in evidence.values()})),
                    "relatedFile": example,
                    "relatedResult": verdict,
                    "relatedSource": source,
                }
            )


def rechecked(reports, supplements=()):
    """Replace whole pinned cases in explicit order, never just passing stages."""
    cases = {}
    catalog = {filename(row).name: row["sha256"] for row in select("all")} if supplements else {}
    for index, path in enumerate([reports[0], *supplements, *reports[1:]]):
        report = json.loads(path.read_text())
        if report.get("missing"):
            raise ValueError(f"{path}: missing fixtures")
        seen = set()
        for case in report["results"]:
            name = case["file"]
            if not case.get("sha256"):
                if case.get("errors"):
                    raise ValueError(f"{path}: failing control or unverified file {name}")
                continue
            if name in seen:
                raise ValueError(f"{path}: duplicate {name}")
            seen.add(name)
            if 0 < index <= len(supplements):
                if name in cases or catalog.get(name) != case["sha256"]:
                    raise ValueError(f"{path}: duplicate or unpinned supplement {name}")
            elif index and cases.get(name, {}).get("sha256") != case["sha256"]:
                raise ValueError(f"{path}: unknown or changed file {name}")
            if "full" not in case and not case.get("errors"):
                raise ValueError(f"{path}: no full test for {name}")
            cases[name] = {**case, "report": path.name}
        if not seen:
            raise ValueError(f"{path}: no pinned files")
    return list(cases.values())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("report", type=Path)
    parser.add_argument(
        "--supplement",
        action="append",
        default=[],
        type=Path,
        help="Add new manifest entries absent from the baseline before applying rechecks",
    )
    parser.add_argument(
        "--recheck",
        action="append",
        type=Path,
        help="Update matching pinned full cases from this report, in argument order",
    )
    parser.add_argument(
        "--exact-models", action="store_true", help="Keep regional EXIF labels separate"
    )
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--models", action="store_true", help="Group pinned results by camera")
    group.add_argument("--formats", action="store_true", help="Group by camera and format family")
    group.add_argument("--missing", action="store_true", help="List unfilled documented targets")
    args = parser.parse_args()
    results = (
        rechecked([args.report, *(args.recheck or [])], args.supplement)
        if args.recheck or args.supplement
        else json.loads(args.report.read_text())["results"]
    )
    if (args.models or args.formats or args.missing) and not any(r.get("sha256") for r in results):
        parser.error("Model coverage requires a camera manifest run")
    if args.missing:
        writer = csv.DictWriter(
            sys.stdout,
            fieldnames=[
                "brand",
                "model",
                "format",
                "targetModels",
                "output",
                "compatibilityOnly",
                "source",
                "relatedFile",
                "relatedResult",
                "relatedSource",
            ],
            lineterminator="\n",
        )
        writer.writeheader()
        writer.writerows(gaps(results, rows("targets.csv"), exact=args.exact_models))
        raise SystemExit()
    output = (
        list(models(results, rows("targets.csv"), args.formats, exact=args.exact_models))
        if args.models or args.formats
        else [record(r) for r in results]
    )
    writer = csv.DictWriter(sys.stdout, fieldnames=list(output[0]), lineterminator="\n")
    writer.writeheader()
    writer.writerows(output)
