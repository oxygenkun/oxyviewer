"""Build a pinned raw.pixls.us download list from an upstream JSON snapshot."""

import csv
import json
import re
import sys
from pathlib import Path

# Camera labels, not upload dates. Keep regional model strings for EXIF tests.
MODELS = {
    "Canon": r"EOS (?:200D.*|250D|2000D|4000D|6D Mark II|77D|800D|850D|90D|Kiss (?:M|X9)|M(?:100|200|50.*|6.*)|R(?!ebel).*|Rebel (?:SL[23]|T7i?|T100))|EOS-1D X Mark III|PowerShot (?:G1 X Mark III|G5 X Mark II|G7 X Mark III|G9 X Mark II|SX70 HS|V1)",
    "Sony": r"DSC-(?:HX9[59]|RX(?:0.*|100M(?:5A|6|7A?)|10M[45]|1RM3))|ILCE-(?:1(?:M2)?|6(?:100|400A?|600|700)|7(?:C.*|M[345]|RM[345]A?|SM3)|9.*)|ILME-.*|ILX-LR1|ZV-.*",
    "Nikon": r"COOLPIX (?:P1000|P1100|P950|A1000)|D(?:3500|6|7500|780|850)|Z.*",
    "Fujifilm": r"GFX.*|X-(?:A[57]|E[345]|H.*|M5|Pro3|S[12]0|T(?:[345]|[12]00|20|30.*|50))|X100(?:F|V|VI)|XF10",
    "Panasonic": r"DC-(?!FZ45).*",
    "Ricoh": r"GR IIIx?(?: HDF)?|GR IV.*|THETA .*",
    "Sigma": r"fp(?: L)?|BF|sd Quattro H",
}


def catalog(data):
    rows = {}
    for make, model, mode, _, remark, license_tag, _, raw, _ in data:
        if not re.fullmatch(MODELS.get(make, r"(?!)"), model, re.IGNORECASE):
            continue
        if "creativecommons.org/publicdomain/zero/1.0/" not in license_tag:
            continue
        url = re.search(r"href='([^']+)'", raw)[1]
        ident, name = re.fullmatch(
            r"https://raw\.pixls\.us/getfile.php/(\d+)/nice/(.+)", url
        ).groups()
        sha = re.search(r">([0-9a-f]{64})<", raw)[1]
        rows[sha] = (make, model, Path(name).suffix.upper()[1:], ident, mode, remark, sha, name)
    return sorted(rows.values())


if __name__ == "__main__":
    entries = catalog(json.loads(Path(sys.argv[1]).read_text())["data"])
    if not entries:
        raise SystemExit("No matching CC0 camera samples")
    with Path(__file__).with_name("raw.csv").open("w", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(["make", "model", "format", "id", "mode", "remark", "sha256", "name"])
        writer.writerows(entries)
