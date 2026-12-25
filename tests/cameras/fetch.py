"""Restore pinned camera samples. Rerunning verifies existing files before reuse."""

import argparse
import csv
import gzip
import hashlib
import shutil
import subprocess
import tempfile
import zipfile
from concurrent.futures import ThreadPoolExecutor, as_completed
from pathlib import Path, PurePosixPath
from urllib.parse import quote, urlsplit

HERE = Path(__file__).resolve().parent
ROOT = HERE.parent / "fixtures" / "cameras"
SCOPES = (
    "smoke",
    "regression",
    "hdr",
    "window",
    "large",
    "active",
    "developed",
    "libraw",
    "embedded",
    "containers",
    "previews",
    "representative",
    "models",
    "nonraw",
    "jpeg",
    "tiff",
    "heif",
    "pairs",
    "directions",
    "detail",
    "public",
    "all",
)
HEIF = {".HIF", ".HEIF", ".HEIC"}
JPEG = {".JPG", ".JPEG"}
TIFF = {".TIF", ".TIFF"}
STILL_FORMATS = {"jpeg": JPEG, "heif": HEIF, "tiff": TIFF}
NONRAW = HEIF | JPEG | TIFF | {".HSP"}
# Fotopolis publishes multi-gigabyte ZIPs. Fetch only enough MiB for the
# first RAW member, verify the extracted file, and discard the archive prefix.
ARCHIVE_PREFIXES = {
    "BF-RAW.zip": (30, "BF RAW"),
    "Fujifilm-X-T6-RAW.zip": (112, "Fujifilm-X-T6-RAW"),
    "NIKON_Z70-RAW.zip": (56, "NIKON_Z70-RAW"),
    "SIGMA-FP2-RAW.zip": (64, "SIGMA-FP2-RAW"),
}
SMOKE_RAW = {"6932", "4694", "6618", "6123", "7790", "7273", "5818", "3381", "2494", "2612"}
# A fixed public subset for a passing correctness gate. Keep known failures
# in smoke and all, independent of this selection.
REGRESSION = {
    "2428.CR2",
    "sony_ilce_1.HIF",
    "3382.CR3",
    "fujifilm_gfx_50r.JPG",
    "5417.ARW",
    "8630.RW2",
    "BF_00026.DNG",
    "canon_eos_r8.CR3",
    "nikon_z50.NEF",
    "ricoh_gr_iii_22.DNG",
    "sony_rx0.JPG",
    "panasonic_dc_gh7.JPG",
    "sigma_fp.JPG",
    "fujifilm_instax_mini_liplay.JPG",
    "AJKL0637.HIF",
    "DSC_0090.HIF",
    "IMG-20231005-0685.hif",
    "A7C01843.hif",
}
SMOKE_NATIVE = {
    "sony_a7c_ii.JPG",
    "canon_eos_r5.JPG",
    "nikon_z8.JPG",
    "fujifilm_x_t5.JPG",
    "panasonic_lumix_s5ii.JPG",
    "sigma_fp.JPG",
    "ricoh_gr_iii.JPG",
    "fujifilm_x_half.JPG",
    "AJKL0637.HIF",
    "DSCF9627.HIF",
    "IMG-20231005-0685.hif",
    "A7C01843.hif",
    "DSC_0090.HIF",
}


def rows(name):
    with (HERE / name).open() as stream:
        return list(csv.DictReader(stream))


PAIRS = {r["raw"]: r["reference"] for r in rows("pairs.csv")}
REGIONAL_PAIRS = {r["omit"]: r["keep"] for r in rows("regional-pairs.csv")}


def region_index():
    # Only the documented RAW extension and JPEG share a regional label.
    # Support for a different file type must be established independently.
    index = {}
    for row in rows("regions.csv"):
        for name in [row["model"], *row["aliases"].split("|")]:
            for ext in (row["raw"], "JPG"):
                key = row["brand"], name, ext
                if key in index:
                    raise ValueError(f"Duplicate regional label {key}")
                index[key] = row["model"]
    return index


REGIONS = region_index()


def regional_model(brand, model, ext):
    return REGIONS.get((brand, model, ext), model)


COMPATIBILITY = {
    "L0104435.JPG": "Progressive JPEG with MPF primary length greater than the file size",
    "wiki178910663.JPG": "Portrait raster rotated outside camera, IFD1 still oriented 8",
    "test.heif": "ExifTool marker",
    "nikon_zr_hlg.hif": "Privacy fields removed by source",
    "3255.ARQ": "Pixel Shift composite",
    **{f"{i}.DNG": "CinemaDNG video frame" for i in range(7278, 7284)},
}
LIMITATIONS = {
    **COMPATIBILITY,
    "ricoh_wg_6.JPG": "MPF secondary offset out of range, both JPEG streams present",
    "sony_ilce_1.HIF": "Uniform dark frame",
    "canon_eos_r5_pq.HIF": "Near-uniform dark frame",
}


def direction_targets():
    # Keep HEIF irot separate from EXIF. The paired camera file must
    # independently agree with the declared direction of its RAW.
    targets = {}
    for row in rows("directions.csv"):
        fields = {key: int(row[key]) for key in ("orientation", "rotation") if row[key]}
        name = row["file"]
        targets[name] = fields
        if name in PAIRS:
            targets[PAIRS[name]] = fields
    return targets


DIRECTIONS = direction_targets()


def replacements(scope):
    column = {"previews": "preview", "representative": "full"}[scope]
    omit = REGIONAL_PAIRS.copy()
    for row in rows("repetitions.csv"):
        if row[column]:
            if row["omit"] in omit:
                raise ValueError(f"Duplicate replacement for {row['omit']}")
            omit[row["omit"]] = row[column]
    return omit


def select(scope):
    if scope in ("previews", "representative"):
        skip = replacements(scope)
        catalog = {filename(r).name: r for r in select("all")}
        kept = {name: row for name, row in catalog.items() if name not in skip}
        if skip.keys() - catalog.keys() or set(skip.values()) - kept.keys():
            raise ValueError(f"Unresolved replacement for {scope}")
        return list(kept.values())
    raw = rows("raw.csv")
    native = rows("native.csv")
    if scope == "containers":
        return [r for r in raw + native if filename(r).suffix.upper() in {".HSP", ".X3F"}]
    if scope in ("window", "large", "active", "embedded", "developed", "libraw"):
        catalog = {filename(r).name: r for r in raw + native}
        if scope == "developed":
            return [catalog[r["file"]] for r in rows("active.csv") if r["source"] == "sensor"]
        return [catalog[r["file"]] for r in rows(f"{scope}.csv")]
    if scope in ("regression", "hdr"):
        selected = REGRESSION if scope == "regression" else {r["file"] for r in rows("hdr.csv")}
        files = selected | {PAIRS[n] for n in selected if n in PAIRS}
        return [r for r in native + raw if filename(r).name in files]
    if scope in STILL_FORMATS:
        extensions = STILL_FORMATS[scope]
        return [r for r in native if Path(r["file"]).suffix.upper() in extensions]
    if scope in ("nonraw", "detail"):
        return [
            r
            for r in native
            if Path(r["file"]).suffix.upper() in NONRAW
            or (scope == "detail" and r["file"] in PAIRS)
        ]
    if scope == "directions":
        return [r for r in native if r["file"] in DIRECTIONS]
    if scope == "pairs":
        files = set(PAIRS) | set(PAIRS.values())
        return [r for r in native if r["file"] in files]
    if scope == "public":
        native = [r for r in native if not r["url"].startswith("archive/")]
    if scope == "smoke":
        return [r for r in raw if r["id"] in SMOKE_RAW] + [
            r for r in native if r["file"] in SMOKE_NATIVE
        ]
    first = {}
    for row in sorted(raw, key=lambda r: r["id"] not in SMOKE_RAW):
        first.setdefault((row["make"], row["model"], row["format"]), row)
    selected = native + list(first.values())
    if scope == "models":
        return selected
    ids = {r["id"] for r in first.values()}
    return selected + [r for r in raw if r["id"] not in ids]


def downloads(scope):
    # The isolated oracle reads each RAW's companion even for a fixed
    # navigation sequence that does not display the companion itself.
    selected = select(scope)
    names = {filename(row).name for row in selected}
    needed = {PAIRS[n] for n in names if n in PAIRS} - names
    if needed:
        catalog = {filename(row).name: row for row in select("all")}
        selected.extend(catalog[name] for name in sorted(needed))
    return selected


def filename(row):
    if "file" in row:
        root = ROOT.parent if row["url"].startswith("archive/") else ROOT
        return root / row["file"]
    return ROOT / f"{row['id']}.{row['format']}"


def verify(path, row):
    with path.open("rb") as stream:
        if hashlib.file_digest(stream, "sha256").hexdigest() != row["sha256"]:
            raise ValueError(f"Checksum mismatch for {path}")


def download_url(row):
    return (
        row.get("url")
        or f"https://raw.pixls.us/getfile.php/{row['id']}/nice/{quote(row['name'], safe='')}"
    )


MAX_MEMBER = 128 * 1024**2


def extract_sample(archive_path, suffix, name):
    # Only write to a private, fixed path. Archives may contain folders and
    # macOS metadata. Never choose between duplicate basenames.
    dest = archive_path.with_name("unpacked")
    if suffix == ".zip":
        with zipfile.ZipFile(archive_path) as archive:
            matches = [
                item
                for item in archive.infolist()
                if not item.is_dir() and PurePosixPath(item.filename).name == name
            ]
            if len(matches) != 1 or matches[0].file_size > MAX_MEMBER:
                raise ValueError(f"Expected one bounded ZIP member for {name}")
            with archive.open(matches[0]) as source, dest.open("xb") as target:
                shutil.copyfileobj(source, target)
    elif suffix == ".gz":
        with gzip.open(archive_path) as source, dest.open("xb") as target:
            while block := source.read(1024 * 1024):
                if target.tell() + len(block) > MAX_MEMBER:
                    raise ValueError(f"Oversized gzip sample for {name}")
                target.write(block)
    else:
        return archive_path
    return dest


def fetch(row):
    target = filename(row)
    if target.exists():
        verify(target, row)
        return
    if target.parent != ROOT:
        raise FileNotFoundError(f"Restore {target.name} from the local Sony archive")
    if shutil.disk_usage(ROOT).free < 10 * 1024**3:
        raise OSError("Less than 10 GiB free")
    url = download_url(row)
    with tempfile.TemporaryDirectory(dir=ROOT) as directory:
        temp = Path(directory) / "sample"
        prefix = ARCHIVE_PREFIXES.get(url.removeprefix("https://files.fotopolis.pl/"))
        extra = []
        if prefix:
            size = prefix[0] * 1024**2
            extra = ["--range", f"0-{size - 1}", "--max-filesize", str(size)]
        subprocess.run(
            [
                "curl",
                "-fsSL",
                "--retry",
                "2",
                "--retry-max-time",
                "90",
                "--max-time",
                "360",
                "--proto",
                "=https",
                *extra,
                "-o",
                temp,
                url,
            ],
            check=True,
        )
        if prefix:
            extracted = temp.with_name("unpacked")
            with extracted.open("wb") as dest:
                subprocess.run(
                    ["tar", "-xOf", temp, "--fast-read", f"{prefix[1]}/{target.name}"],
                    check=True,
                    stdout=dest,
                    timeout=30,
                )
            temp = extracted
        else:
            temp = extract_sample(
                temp, PurePosixPath(urlsplit(url).path).suffix.lower(), target.name
            )
        verify(temp, row)
        target.hardlink_to(temp)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("scope", choices=SCOPES)
    args = parser.parse_args()
    ROOT.mkdir(parents=True, exist_ok=True)
    failed = 0
    with ThreadPoolExecutor(max_workers=3) as pool:
        jobs = {pool.submit(fetch, row): filename(row) for row in downloads(args.scope)}
        for i, job in enumerate(as_completed(jobs), 1):
            if error := job.exception():
                failed += 1
            print(f"{i}/{len(jobs)} {jobs[job].name} {error or 'ok'}", flush=True)
    raise SystemExit(bool(failed))
