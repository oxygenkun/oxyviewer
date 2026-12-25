"""Build a standalone Chinese camera test report from one release and its pinned inputs."""

import argparse
import json
import sys
from pathlib import Path
from urllib.parse import urlsplit

import evidence
import fetch
import latency
import matrix
import rendering
from repetitions import complete

TEMPLATE = Path(__file__).with_name("report.html")


def source_link(text):
    url = (text.split() or [""])[0]
    parts = urlsplit(url)
    return url if parts.scheme in ("https", "http") and parts.hostname else ""


def verified_reads(full, metadata, catalog):
    if metadata.get("scope") != "all" or full["binarySha256"] != metadata["binarySha256"]:
        raise ValueError("Use a full run and metadata batch from one release")
    cases = complete(full, catalog)
    reads = complete(metadata, catalog)
    for name, row in reads.items():
        if row["sha256"] != catalog[name]["sha256"] or cases[name]["sha256"] != row["sha256"]:
            raise ValueError(f"{name}: inconsistent image hashes")
        if not row.get("expected") or not row.get("capture"):
            raise ValueError(f"{name}: missing inspector evidence")
    return reads


def photo(case, read, patch, source):
    row = matrix.record(case)
    brand = row["make"].upper().split()[0]
    ext = matrix.family(row["format"])
    fidelity = rendering.evaluate(case, patch)
    # Keep performance observations even for cases that failed a color check.
    errors = list(case["errors"])
    if patch["patchStatus"] == "failed" and not errors:
        errors.append("same-file patch failed")
    metadata_errors = list(read["errors"])
    if case.get("capture") != read["capture"]:
        metadata_errors.append("inspector changed between single-photo and batch reads")
    return {
        "file": row["file"],
        "brand": brand,
        "model": row["model"],
        "group": fetch.regional_model(brand, row["model"], ext),
        "format": row["format"],
        "family": ext,
        "full": row["full"],
        "orientation": row["orientation"],
        "rotation": row["rotation"],
        "thumbnail": row["thumbnail"],
        "preview": row["preview"],
        "source": source_link(source),
        "render": fidelity,
        "transitionMAE": case["transition"]["identityMAE"],
        "cameraMAE": row["fullMAEMax"],
        "cameraReference": row["fullReference"] or row["reference"],
        "region": patch["region"],
        "detailMAE": patch["maxChannelMAE"],
        "detailReference": patch["reference"],
        "patchFailed": patch["patchStatus"] == "failed",
        "edgeRatio": patch["edgeRatio"],
        "companion": row["metalComparison"],
        "companionMAE": row["metalMAEMax"],
        "systemMAE": row["systemMetalMAEMax"],
        "backend": row["first.preview.backend"],
        "decode": row["first.preview.decodeMs"],
        "encode": row["first.preview.encodeMs"],
        "pixels": row["first.preview.pixelsMs"],
        "pages": row["pages"],
        "firstPage": row["firstPageMs"],
        "slowestRegion": max(case.get("pageMs", [])[1:], default=None),
        "ms": case["ms"],
        "batchMs": [entry["metadata"] for entry in read["ms"]],
        "capture": read["capture"],
        "expected": read["expected"],
        "metadataErrors": metadata_errors,
        "errors": errors,
        "overBudget": row["overBudget"],
        "limit": row["limitation"],
        "compatibility": row["compatibilityOnly"],
        "hash": row["sha256"],
        "record": row["report"],
    }


def service_recheck(report, build):
    """Keep separate runs visible without replacing a slow full-run measurement."""
    if report["binarySha256"] != build:
        raise ValueError("Service recheck requires the same release")
    names = {row["file"] for row in report["results"] if row.get("sha256")}
    for scope in latency.SERVICE_SCOPES:
        catalog = {fetch.filename(row).name: row for row in fetch.select(scope)}
        if names == catalog.keys():
            return {
                "scope": scope,
                "errors": sum(bool(row["errors"]) for row in report["results"]),
                "stages": latency.evaluate(report, catalog, {}, scope),
            }
    raise ValueError("Expected a complete JPEG or HEIF service recheck")


def dataset(full_path, metadata_path, rechecks=()):
    full = json.loads(full_path.read_text())
    metadata = json.loads(metadata_path.read_text())
    catalog = {fetch.filename(row).name: row for row in fetch.select("all")}
    reads = verified_reads(full, metadata, catalog)
    large = {r["file"]: (int(r["width"]), int(r["height"])) for r in fetch.rows("large.csv")}
    budgets = latency.evaluate(full, catalog, large)
    patches = {row["file"]: row for row in evidence.audit([full_path])}
    cases = complete(full, catalog)
    photos = []
    for name, case in cases.items():
        row = catalog[name]
        photos.append(
            photo(case, reads[name], patches[name], row.get("source") or fetch.download_url(row))
        )
    gaps = list(matrix.gaps(cases.values(), fetch.rows("targets.csv")))
    for item in gaps:
        item["source"] = source_link(item["source"])
    build = full["binarySha256"]
    if len({path.resolve() for path in rechecks}) != len(rechecks):
        raise ValueError("Duplicate service recheck")
    return {
        "build": build,
        "budgets": budgets,
        "photos": photos,
        "gaps": gaps,
        "rechecks": [service_recheck(json.loads(path.read_text()), build) for path in rechecks],
    }


def render(data):
    # The report can contain arbitrary EXIF text, including a closing script tag.
    payload = json.dumps(data, ensure_ascii=False, allow_nan=False, separators=(",", ":"))
    template = TEMPLATE.read_text()
    for ext in ("css", "js"):
        template = template.replace(
            f"__REPORT_{ext.upper()}__", TEMPLATE.with_suffix("." + ext).read_text()
        )
    return template.replace("__REPORT_DATA__", payload.replace("<", r"\u003c"))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("full", type=Path)
    parser.add_argument("metadata", type=Path)
    parser.add_argument(
        "--recheck",
        type=Path,
        action="append",
        default=[],
        help="Separate JPEG or HEIF service run from this release. Repeat for each run.",
    )
    args = parser.parse_args()
    try:
        sys.stdout.write(render(dataset(args.full, args.metadata, args.recheck)))
    except (KeyError, ValueError, TypeError, OSError) as error:
        parser.error(str(error))


if __name__ == "__main__":
    main()
