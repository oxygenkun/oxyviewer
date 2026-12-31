# Camera integration checks

Use a Mac with Metal, a release build, Python 3.11+, curl, bsdtar and ExifTool.
SDR range verification for Sony and Panasonic and HSP full checks also need FFmpeg and ffprobe. Follow
the [native build setup](../../CONTRIBUTING.md) first. All photos, temporary
profiles and reports stay outside Git. No downloads run in cargo test.
The [December 2026 measurements](../../docs/research/2026-12-24-camera-integration.md)
list the current failures and coverage limits.

```sh
uv venv tests/fixtures/cameras/.venv --python 3.13
source tests/fixtures/cameras/.venv/bin/activate
uv pip install -r tests/cameras/requirements.txt
cargo build --release --locked -p oxyviewer-gpui --features quality-check
python -m unittest discover -s tests/cameras
python tests/cameras/check.py --scope controls --full
python tests/cameras/check.py --scope tiff-controls --full
python tests/cameras/fetch.py tiff
python tests/cameras/check.py --scope tiff --full --enforce-budgets
cargo test --locked -p oxy-media --lib tiff -- --include-ignored
python tests/cameras/fetch.py regression
python tests/cameras/check.py --scope regression --full
python tests/cameras/fetch.py heif
python tests/cameras/check.py --scope heif --full --enforce-budgets
cargo test --locked -p oxy-media camera_items_only_satisfy_the_grid_request -- --ignored
python tests/cameras/fetch.py hdr
python tests/cameras/check.py --scope hdr --enforce-budgets
python tests/cameras/fetch.py window
python tests/cameras/window.py --enforce-budgets --rss-mib 2560
python tests/cameras/window.py --reverse --enforce-budgets --rss-mib 2560
```

The HEIF scope requires the Sony archive described below.

To exercise explicit embedded XMP sync with ExifTool, restore
`AJKL0637.HIF`, `DSC_0090.HIF`, `DSCF9627.HIF`, `P1031554.HIF` and the
archived Sony `DSC00449.HIF`. The tests edit temporary copies, check repeated
sync and clear the markings.

```sh
cargo test --locked -p oxy-core --lib hif_round_trip -- --include-ignored --nocapture
```

The **window** check needs Node.js and an unlocked display. A confirmed
macOS console lock stops the run before launch and preserves earlier reports.
It verifies the nineteen [ordered inputs](window.csv) by SHA-256, then drives a release
GPUI window with the existing perf runner. It checks selection order, preview
aspect, exact oriented full dimensions, tile byte totals, metadata delivery,
at most one media open per selection, lease drain and core shutdown.
The optional budget applies to the first frame callback (800 ms), which is a
proxy for presentation. When a 512 px HEIF placeholder appears first, the full
surface must arrive within the same 800 ms deadline. The regular stable preview
check runs separately. The optional RSS limit checks the whole process using
macOS time -l. It does not describe a decoder allocation. A slow selection logs visibility and frame state
after five seconds and times out after 150 seconds. Results go to
`window.json` or `window-reverse.json` in the fixture folder. The separate
`check.py --scope window --full` command checks GPU readback and color for
the same inputs in isolation. For the two 102 MP GFX photographs the window
must show the center in actual pixels, then replace it with the top left on
pan. Check the region's tile count and byte total independently of the
oriented canvas dimensions. The download restores four companion JPEGs and two HIFs
for this separate check. See the HSP reference requirements below.

The **active** check pins [461 oriented camera frames](active.csv). Run
the following after building the release probe. Expect a nonzero exit while
full color still differs from the camera on some RAWs.

```sh
python tests/cameras/fetch.py active
cargo test --locked -p oxy-metadata-parser rx0_full_frame_matches_the_tagged_default_of_the_rx0_ii -- --ignored
python tests/cameras/check.py --scope active --full --system-raw
```

ExifTool's selected crop and the delivered full frame must both match the
pinned width and height exactly. The source column pins sensor or embedded
delivery. For a full-size JpgFromRaw or JpgFromRaw2,
also require embedded delivery. This covers Sony IFD2 images whose storage
tiles extend beyond the selected frame and LUMIX sector padding. This catches a change of decoder even if
the developer produces a frame of the same size. Normal non-full checks
continue to enforce camera aspect. The fetch includes any paired references.

The **embedded** check pins the [camera JPEG tag and oriented dimensions](embedded.csv)
for 364 RAWs. The reference is extracted by ExifTool. The viewer must actually
deliver an embedded image. A change to sensor development, a different reference
tag or a size change fails the test even when the aspect and average color match.
This scope includes 39 camera crops. For example, a stored 3:2 JPEG can carry
a square shooting area. Crop in stored coordinates before applying the RAW
orientation. Never rescale a smaller JPEG to stand in for a native patch.
Embedded photos do not count as separate camera JPEG files.

```sh
python tests/cameras/fetch.py embedded
python tests/cameras/check.py --scope embedded --full --enforce-budgets
```

The **hdr** check requires 512×341 thumbnails and 1620×1080 previews for
the [eleven pinned RAWs](hdr.csv). Run `python tests/cameras/check.py --scope hdr --full --system-raw`
to check the precise camera frame, including right and bottom padding on the
Canon HEVC grid. Four Canon captures have paired HIFs. The other six use
the in-camera HEVC preview for whole-frame color. All ten require a native
patch from the HEVC grid in the first CRAW track. The EOS-1D X Mark III
sets the high-tier bit in the HEVC configuration. Check the profile, chroma
sampling and 10-bit component depths in both tiers. ExifTool reads its geometry and sample table.
The test bounds the sample within media data, decodes the intersecting tiles
with ColorSync and assembles the matching patch without padding or scaling. The Z8 full frame uses sensor development. Its color
difference from the paired HIF remains a failure even when the separate
system comparison passes. Verify that Full and Preview stay separate across
cache hits with the following commands after restoring both hdr and window.

```sh
cargo test --locked -p oxy-media hdr_preview_and_grid_retain_distinct_cache_identities -- --ignored
cargo test --locked -p oxy-media decodes_canon_pq_native_extents_before_orientation -- --ignored
```

For the Windows camera paths, point `OXY_FFMPEG_DIR` at the directory
containing the packaged `oxy-ffmpeg` and `oxy-ffprobe`. The following checks
use the S5, AJKL0637 and DSC_0090 fixtures, including both matched HIFs.
The padding check additionally needs 6585.CR3 and 7881.CR3. On macOS the
FFmpeg comparisons exercise the Windows adapter directly, while the cache
and handoff tests still use ImageIO.

Run `pnpm ffmpeg:prepare` before compiling on Windows to include the Canon
PQ and Nikon HLG tables. The pipeline checks require real libheif hits.
The Z8 test compares the 10-bit path against the paired HIF with per-channel
MAE below 3 and checks cancellation during conversion. It also verifies
the FFmpeg fallback pixel for pixel. The Canon single-picture
test uses AJKL0637.CR3. The matrix needs the ten CR3s in the HDR scope.
Both compare the active RGB area before JPEG encoding. Per-channel MAE must
stay below 1 with matching chroma replication and below 3 against the
original FFmpeg conversion. macOS generates temporary tables for these
tests only. For Full, compare the S5 banded JPEG byte for byte against the
whole-frame encode with the same ICC profile. Compare all active pixels
in the assembled 0637 canvas against independently converted tiles.

```sh
cargo test --locked -p oxy-media --lib -- hsp_bands bitmap_rows_discard libjpeg::stitch
cargo test --locked -p oxy-media --lib native_pq_preview -- --ignored --nocapture
cargo test --locked -p oxy-media --lib native_pq_matrix -- --ignored --nocapture
cargo test --locked -p oxy-media --lib -- --ignored --test-threads=1 canon_pq_matches canon_pq_sequence hsp_ffmpeg nikon_hlg_ffmpeg canon_pq_preview_and_grid selecting_an_hsp hsp_cached_full
cargo test --locked -p oxy-media --lib canon_pq_discards_only_the_verified_sps_padding -- --ignored
```

The fixed **regression** set is a correctness gate with 337.6 MiB of public
inputs. It checks four real EXIF orientations, three RAW/JPEG pairs and HIF
from four camera brands. It includes a Canon CR2 with an embedded bitmap, a square
Canon CR3, a 51 MP GFX JPEG and the α1 dark frame. The second preview
must reuse the stable frame for the five HIF inputs. It does not exercise every RAW developer. The
**smoke** set includes known failures. A nonzero exit and per-file errors
are expected until the corresponding formats and image sizes work. The
`previews`, `representative`, `models`, `nonraw`, `heif`, `detail`, `directions` and `all` scopes also require the [archived Sony fixtures](../fixtures/README.md).
Check selected manifest files with their checksums and paired references
using `python tests/cameras/check.py --pinned DSC_0019.NEF DSC_0019.JPG`.
To check a personal photo, pass its path directly.

| Scope | Files |
| --- | --- |
| controls | Eight temporary asymmetric JPEG charts with EXIF 1–8, including reflections, Display P3 (6), Adobe RGB without ICC (7) and Adobe RGB with ICC (8) |
| tiff-controls | Eight temporary LZW TIFF charts with EXIF 1–8 and the same color profiles, run separately |
| regression | 8 RAWs, 8 JPEGs and 5 HIFs, plus controls |
| containers | 3 Sigma X3F and 5 Panasonic HSP files, plus controls |
| large | Five GFX JPEGs, a 96 MP S5D JPEG, 29 RAFs and ten high-resolution LUMIX RW2 files, plus controls |
| active | 61 ARW, one ARQ, 117 NEF, 107 RAF, 168 RW2 and seven DNG files, plus controls |
| developed | 312 sensor-developed RAWs from active, plus controls |
| libraw | Three fallback RAW files with pinned sensor grids, plus controls. Requires `--full` and the optional rawpy environment below |
| embedded | 364 RAW files with a native camera JPEG, plus controls |
| hdr | Ten Canon PQ CR3s, one Nikon HLG NEF and five paired HIFs, plus controls |
| window | Nineteen public photos from seven brands, plus controls when run via check.py |
| smoke | 10 RAWs, 8 camera JPEGs and 5 HIFs, plus controls |
| jpeg | 271 public JPEGs, including MPO primary frames, plus controls |
| heif | 44 HIFs and three HEIFs, plus controls |
| tiff | Nikon D850 Adobe RGB and Z 6 sRGB TIFF originals, plus controls |
| nonraw | 271 JPEGs, 44 HIFs, three HEIFs, five HSP files and two TIFFs, plus controls |
| pairs | 51 [RAW and JPEG/HIF pairs](pairs.csv) from seven brands, plus controls |
| directions | 63 real photos with [pinned orientations](directions.csv), including the archived DSC00449.HIF, plus controls |
| detail | All 325 non-RAW files and the 51 paired RAWs, plus controls |
| previews | 845 files for metadata, thumbnails and base previews, plus controls |
| representative | 1,015 files retaining full-resolution modes and backend differences, plus controls |
| models | One RAW per source model label and extension, all of native.csv, plus controls |
| public | All public samples plus controls, excluding the five local Sony files |
| all | All pinned inputs including compression, bit-depth and aspect variants, plus controls |
| available | Only downloaded inputs plus controls, listing missing files separately |

For the larger sets use the same scope with both scripts. The 1,040 files
occupy 31.09 GiB. Allow at least 42 GiB of free space plus room for
builds. Downloads use three workers and stop admitting new files below 10 GiB
free. Re-run fetch.py to retry failures. If a source such as Wikimedia
Commons returns HTTP 429, wait for its rate limit to expire before retrying. Existing files are checked by SHA-256
and never overwritten. Named checks fail on missing inputs or checksum changes
except for absent files explicitly excluded by `available`. Explicit paths
bypass the manifests.

```sh
python tests/cameras/fetch.py public
python tests/cameras/check.py --scope public
python tests/cameras/matrix.py tests/fixtures/cameras/public.json > tests/fixtures/cameras/public.csv
```

## Selecting representative cases

```sh
python tests/cameras/fetch.py previews
python tests/cameras/check.py --scope previews
python tests/cameras/fetch.py representative
python tests/cameras/check.py --scope representative --full
```

The [regional model list](regions.csv) follows the linked Adobe Camera Raw
catalog, with a separate [G95D and G99D regional listing](https://www.digitalcameraworld.com/news/panasonic-is-back-with-another-new-camera-that-isnt-really-new).
[RawSpeed](https://github.com/darktable-org/rawspeed/blob/develop/data/cameras.xml)
also uses the same sensor and crop data for both. Keep the D revision
separate from the earlier G95. Only a listed RAW extension and JPEG share a model name for
coverage. Use `--exact-models` with `--models`, `--formats` or `--missing` to
see exact EXIF identities. The default reports keep them in `observedModels`.
The [15 regional substitutions](regional-pairs.csv) also require matching
recording settings, orientation, dimensions, crop and encoding in the audit.
Differences in image quality and RAW versus RAW+JPEG keep a case separate.

[Same-model substitutions](repetitions.csv) are fixed per test stage. A blank
means keep that file. The preview set omits another 180 files. Full checks
omit only 10 because compression, bit depth, mode, delivery and tile counts
matter. Keep all five HSP files for full checks because
their whole-frame and native-region color verdicts differ. Both scopes preserve the paired captures, direction cases, smoke, window and
regression sets, limitations, observed budget violations and failure classes
from the baseline. Inspect the per-file CSV columns `previewRepresentative`
and `fullRepresentative`. New samples run by default. `all` keeps every input.
Use the full manifest to measure percentiles across all files.

To propose a new list after running both complete checks and audit, run
the following and review the diff. Selection uses the slowest first-read
example in each group. Do not regenerate from a partial run or silently
change the sample set during a comparison.

```sh
c=tests/fixtures/cameras
python tests/cameras/repetitions.py "$c/results.json" "$c/results-full.json" "$c/provenance.csv" > "$c/proposed.csv"
diff -u tests/cameras/repetitions.csv "$c/proposed.csv"
```

## Provenance and gaps

The target window is 2016-12-24 through 2026-12-24. Camera names are a curated
candidate list. Neither repository upload dates nor EXIF capture times prove
a model's release date. Regional names, preproduction firmware and model aliases
can differ. The catalogs do not establish full coverage of every camera or
native output option in the window.

- [raw.csv](raw.csv) pins CC0 rows from [raw.pixls.us](https://raw.pixls.us/).
  Keep the upstream mode and remarks, even for variants with the same extension.
  Some Sigma DNGs are individual CinemaDNG frames and Sony ARQ is a pixel-shift
  composite. Treat these as additional compatibility cases. Review model filters
  in catalog.py before refreshing from a saved snapshot.
- [native.csv](native.csv) pins additional camera files, the source page and the
  checksum of the actual image. Sources include the [DxO Z8 samples](https://forum.dxo.com/t/schedule-for-nikon-z8-support/33190/5),
  [Photography Blog](https://www.photographyblog.com/reviews),
  [Optyczne](https://www.optyczne.pl/20827-news-Sigma_BF_%E2%80%93_zdj%C4%99cia_przyk%C5%82adowe.html),
  [Sony RX10 V](https://www.optyczne.pl/22303-news-Sony_RX10_V_-_zdjecia_przykladowe.html),
  [Ricoh GR IV HDF](https://www.ricoh-imaging.co.jp/english/products/gr-4/ex/),
  [RAW Files](https://www.raw-files.com/ricoh.html), [Ricoh](https://www.ricoh-imaging.co.jp/english/products/gr-4-mono/ex/),
  [GR IV Monochrome DNG](https://github.com/CyberTimon/RapidRAW/issues/2214),
  [THETA developer community](https://community.theta360.guide/t/theta-z1-sample-dng-raw-images/4472),
  [THETA X HDR-DNG](https://community.theta360.guide/t/howto-stitch-hdr-dng-360-images-from-ricoh-theta-x/9934),
  [Fotopolis](https://www.fotopolis.pl/testy/aparaty/38452-sigma-bf-pierwsze-wrazenia-i-zdjecia-przykladowe),
  [dkamera](https://www.dkamera.de/datenblatt/sony-alpha-7r-vi/bilder.html),
  [ITmedia FV-100](https://www.itmedia.co.jp/news/article/2001/22/1200122024/2),
  [Instax WIDE Evo FI028](https://www.instantphoto.eu/fuji/wide_wide_evo.htm),
  [Fotopolis SQ10](https://www.fotopolis.pl/testy/aparaty/28705-instax-square-sq10-test-aparatu/strona/2-fotografowanie),
  [HardwareZone PowerShot PICK](https://www.hardwarezone.com.sg/lifestyle/photography/review-canon-powershot-pick-ai-camera-review-candid-shots-face-object-tracking-features-price),
  [Digital Camera Watch](https://dc.watch.impress.co.jp/docs/review/newproduct/1115512.html),
  [DCFever GF10](https://www.dcfever.com/cameras/viewsamples.php?picture=18271),
  [DCFever GR IIIx HDF](https://www.dcfever.com/cameras/viewsamples.php?picture=30116),
  [Lumix S5 IIX lens tests](https://www.photographyblog.com/reviews/panasonic_lumix_s_100mm_f2_8_macro_review/sample_images),
  published camera test attachments and the local Sony archive. Rights remain with the respective
  owners. Use for local evaluation under the source terms. Do not redistribute
  the files. Check the original download link, EXIF make/model, dimensions,
  software and file type before adding entries. Exclude known editor exports,
  unidentified cameras and RAW-extracted JPEGs from native coverage.
- The 32 [RawDB](https://rawdb.dnglab.org/) originals in native.csv have
  CC0 1.0 records and per-file SHA-256 values. They include Miron Bogacki’s
  [ILX-LR1](https://rawdb.dnglab.org/sets/Sony/ILX-LR1) set, Stampede’s
  [DC-L10](https://rawdb.dnglab.org/sets/Panasonic/DC-L10) and John Dohmen’s
  [DC-ZS300](https://rawdb.dnglab.org/sets/Panasonic/DC-ZS300).
  Retain the four different crops for each LUMIX and both 4:2:0 and 4:2:2
  portrait HIF files from the ZV-E10 II. The R50 RAW and C-RAW files have
  independently verified matching HIF captures.
- Additional unmodified downloads include the [Sony ILX-LR1 HIF](https://github.com/strukturag/libheif/issues/1406)
  and two portrait files from the [α7R V](https://github.com/strukturag/libheif/issues/1770)
  and [X-H2](https://github.com/jessolmstead/greycard/issues/388#issuecomment-7446751830).
  The former has an irot transform without EXIF orientation. The latter combines
  EXIF orientation 6 with irot 3. Apply the display transform once.
- Two Wikimedia Commons TIFFs have uncompressed RGB strips and Nikon MakerNotes.
  The [D850 photo by Danuta Cholewa](https://commons.wikimedia.org/wiki/File:Kobi%C3%B3r_korona_do%C5%BCynkowa_10.tif)
  uses [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
  The [Z 6 photo by Violinova](https://commons.wikimedia.org/wiki/File:Nebelmeer_auf_dem_Belchen.tif)
  uses [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). Keep
  [credits](commons.csv) with the downloads. The audit checks primary dimensions,
  8-bit RGB layout, compression and strip boundaries independently of the renderer.
- The [FFmpeg FATE HEIF samples](https://fate-suite.ffmpeg.org/heif/) include
  P1001091.HIF, a 1920×1280 10-bit HLG still from the LUMIX DC-S1M2.
- The 40 Wikimedia Commons JPEGs include [Real rism’s GR III HDF capture](https://commons.wikimedia.org/wiki/File:20241116_Infinity_Edit-a-thon.jpg)
  under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/). See [the attribution list](commons.csv) for
  each title, author and license and [native.csv](native.csv) for source links.
  [Chris Sampson’s ILCE-7RM4A file](https://commons.wikimedia.org/wiki/File:BATTERSEA_POWER_STATION-1_090625_CPS.jpg)
  is a compatibility case. The primary raster is already upright, IFD1
  retains orientation 8 and the XMP clock includes an offset. Two other
  ILCE-7RM4A originals now cover this target. The latest eight Commons
  files also cover the DSC-RX100M7A, DC-TZ95D and DC-TZ200D. Examples include two Canon images. [Elvert Barnes, 05.Gathering.Parade.BaltimoreMD.15June2019](https://commons.wikimedia.org/wiki/File:05.Gathering.Parade.BaltimoreMD.15June2019_(48085911988).jpg)
  is under [CC BY-SA 2.0](https://creativecommons.org/licenses/by-sa/2.0/).
  [Gabriel Montta, Bruna tomando cafezinho](https://commons.wikimedia.org/wiki/File:Bruna_tomando_cafezinho.jpg)
  is under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).
- [TZCRC's ILCE-7RM4A JPEG](https://github.com/TZCRC/EXIF-examples/blob/b964ca1d3921003dd637c7f33fcb1706146ef677/Sony_a7R-4/L0104435.JPG)
  has a progressive primary and declares a first MP image longer than the entire file.
  Test it only for compatibility. The Ricoh WG-6 also has an invalid MPF offset.
  Both JPEG streams are present in the latter, with the second starting
  immediately after the primary.
- The [three DC-S5 HSP photographs](https://github.com/Baizhi-Angelica/panasonic-hsp-to-heic/blob/d0a207b87422d01c620e6c9187496c4433598a72/samples/README.md)
  by **Baizhi-Angelica** are under [CC BY-NC-SA 4.0](https://creativecommons.org/licenses/by-nc-sa/4.0/).
  Use them for noncommercial tests. The converted HEIC files are excluded.
  [Optyczne](https://www.optyczne.pl/422.3-Test_aparatu-Panasonic_Lumix_S1R_U%C5%BCytkowanie_i_ergonomia.html)
  supplies another two HSP files from the DC-S1R.
  ExifTool identifies the HSP container as TIFF. Keep the original extension.
  `test.heif` has an ExifTool marker and is a compatibility sample only.
- Among the 44 HIF files, [Sony α1](https://github.com/Exiv2/exiv2/blob/bb47d8c1adac89806402a87312189f1d43243b85/test/data/Sony.HIF)
  and [Canon R5](https://github.com/Exiv2/exiv2/blob/bb47d8c1adac89806402a87312189f1d43243b85/test/data/Canon.HIF)
  are dark frames. They exercise decoding, geometry and metadata, with little
  evidence of orientation or color fidelity. [Immich's Nikon ZR HLG](https://github.com/immich-app/test-assets/pull/31)
  has privacy fields removed. Count it for compatibility only. Other sources
  include [a portrait EOS R8 PQ capture](https://github.com/s46129/PhotoConverter/blob/f9fa150243ef272e6506113c13b7feac4f72f94a/static/samples/IMG_1436.HIF),
  [pillow-heif](https://github.com/bigcat88/pillow_heif/tree/43c45d46a2f8d1fa89a47bedf9a988b3a684cc4e/tests/images),
  [KIM](https://github.com/StefanOltmann/kim/blob/2dda39924650853c31c17b5f69cbbf4b99659246/src/commonTest/resources/de/stefan_oltmann/kim/testdata/full/media_72.hif)
  and [Unterlumen's X-T50 examples](https://github.com/bjblazko/unterlumen/tree/15fb1c79ae7c97f1c4915419c134000889d5de1f/src/examples).
- Additional HDR and SDR originals include the [EOS R7 by medemander](https://github.com/lclevy/canon_cr3/issues/26#issuecomment-1361055296),
  [EOS R10 portrait by paswai](https://github.com/strukturag/libheif/issues/1183#issuecomment-2157738141),
  [EOS R10 landscape](https://github.com/darktable-org/darktable/issues/18197),
  [EOS R6 Mark II Small 2](https://github.com/strukturag/libheif/issues/1820#issuecomment-5591160300)
  and [EOS R5 Mark II by piratenpanda](https://github.com/lclevy/canon_cr3/issues/37).
  The last two cameras exercise both sides of the 4096-pixel preview limit.
  Preserve the source camera’s chosen resolution and the original file extension.
- Also see [Z6III HLG](https://livrevie.blog.fc2.com/blog-entry-190.html),
  [GFX100S II](https://github.com/artemsen/swayimg/issues/458),
  [LUMIX S1RII](https://github.com/kleisauke/net-vips/issues/274),
  [Sony α7CR](https://github.com/storytold/photocraft/issues/7575),
  [FX3](https://github.com/TelegramMessenger/Telegram-iOS/issues/2337)
  and [α7C II portrait HLG](https://github.com/dmitry907/hlg-to-sdr-hdr/blob/a6af542e8320f629e1d45fbe6b397e284ad52d31/samples/DSC03288.heif).
  For nested ZIPs resolve a unique basename. Bound extracted size to 128 MiB
  for ZIP and gzip and verify the hash of the original photo after extraction.
- Missing combinations remain unverified. For example, a Z8 NEF and JPEG do
  not exercise HLG HEIF, so a separate Z8 HLG pair is included. A D850 NEF
  does not exercise [Nikon TIFF](https://onlinemanual.nikonimglib.com/d850/en/07_recording_options_02.html).
  Thumbnail padding and actual camera orientation require original files even
  when all eight generated controls pass.

```sh
curl -fsSL https://raw.pixls.us/json/getrepository.php -o tests/fixtures/cameras/raw.json
python tests/cameras/catalog.py tests/fixtures/cameras/raw.json
```

## Interpreting the report

```sh
python tests/cameras/fetch.py all
python tests/cameras/audit.py > tests/fixtures/cameras/provenance.csv
python tests/cameras/check.py --scope all
python tests/cameras/matrix.py tests/fixtures/cameras/results.json > tests/fixtures/cameras/coverage.csv
python tests/cameras/matrix.py --models tests/fixtures/cameras/results.json > tests/fixtures/cameras/models.csv
```

The audit verifies hashes and container types for every file, including
unsupported inputs. It requires DNGVersion for DNG, TIFF compression 51176
for HSP and accepts the ARW container for ARQ. ExifTool 13.55 can label a
high-efficiency NEF as NRW based on its JPEG thumbnail. Require compression
34713 and NEFCompression 13 or 14 for that exception. The CSV keeps both
catalog and EXIF model labels. Check the exact make and model for native.csv,
and the brand and presence of an EXIF model for regional raw.pixls.us names.
For JPEG, the audit checks encoded and EXIF dimensions when present,
records JPEG process and thumbnail orientation and flags out-of-file MPF
entries for review. The DNG sample format identifies the 16-bit floating
point THETA X capture. Its firmware includes the [HDR-DNG plug-in](https://support.ricoh360.com/news/2024-09-18-01).
Like the Sigma CinemaDNG frames it has no independent camera JPEG.
The audit compares paired exposure fields and EXIF orientation. It distinguishes XMP
metadata-only history, apparent tool markers and unknown changes. Absence
of a marker cannot establish a byte-for-byte camera original.

The model CSV includes counts, latency, directions and failures. It also
checks [documented combinations](targets.csv) against the selected scope.
A verified sample counts towards coverage even if decoding fails. Known
compatibility-only files are counted separately and leave native targets open.
The `--formats` report separates each camera's format families so orientations,
readback counts, failures and P95 timings stay specific to that family. A row with zero
photos is a model to source. For models without an example, provisional
names may need adjustment to match actual EXIF spelling. The targets are
supplementary evidence from manuals and the Adobe Camera Raw catalog.
Use `--missing` to export only unfilled documented targets with their sources.
For [two related revisions](related.csv), the columns `relatedFile`,
`relatedResult` and `relatedSource` identify a test of a similar model in the
same file format. This requires a matching SHA-256, actual EXIF model and
full delivery. The original target remains missing even if the related test
passed. These comparisons do not change the [regional aliases](regions.csv)
or qualify an edited file as a camera original.
The `output` column distinguishes direct shooting (`capture`) from conversions
made in the camera (`in-camera conversion`). A `camera TIFF` entry documents TIFF
support without assuming which camera operation wrote the file. For example,
the [GFX 50S manual](https://app.fujifilm-dsc.com/en/manual/gfx50s/technical_notes/spec/index.html)
limits TIFF output to in-camera RAW conversion. A TIFF made on a computer
cannot fulfill either type of camera output.
Use `--models` and filter for `photos > 0` and `hasJpeg = False` to find
additional JPEG candidates, including differences in model spelling.
An empty missing-target field cannot establish complete coverage. HIF,
HEIF and HEIC share a format family for this comparison only.

Reports go in `tests/fixtures/cameras/` as `results.json` for `all`,
`photos.json` for explicit paths, or the scope name plus `.json` otherwise.
Use `--report PATH` to keep separate runs. Coverage groups actual EXIF make and model strings with
observed extensions, orientation tags and rotation values. It includes failures.
Each new run records the SHA-256 of the release executable and rejects a change
between start and finish. The report retains individual errors, selected metadata, geometry, RGB errors,
and first and repeat timings. Keep reports private when testing personal files.

Each photo runs in a new process with a temporary Core profile. In order, the
probe reads inspector details twice, decodes the visible grid thumbnail twice,
and requests the Loupe base preview twice. Failures in one stage do not suppress
other stages. It checks repeat metadata and full BGRA buffer equality. Each
successful first frame then runs through the Loupe layer on the headless Metal
renderer at 1:1. Readback must exactly match the opaque source pixels in a
centered region up to 512 × 384. Run `pnpm gpui:quality` for additional DPI,
tiled delivery and seam checks.

Run the JPEG detail check on its own with the following commands.

```sh
python tests/cameras/fetch.py jpeg
python tests/cameras/check.py --scope jpeg --full --enforce-budgets
cargo test --locked -p oxy-media large_progressive_thumbnail_ignores_stale_mpf_offsets -- --ignored
```

With `--full`, rebuild the release probe to capture the Metal region at native
resolution. The JSON field `metalRegion` gives x, y, width and height in
display coordinates. For paged frames this comes from a central page.
The PNG is temporary. For a primary JPEG, independently decode the same
region with Pillow, using the first frame of an MPO, EXIF orientation and
the embedded ICC profile. Require each channel of `metalMAE` to be at most
3/255, in addition to exact GPU agreement with the viewer’s source pixels.
The CSV shows the largest channel as `metalMAEMax`.

DCF option JPEGs without ICC use the system AdobeRGB1998 reference profile.
Exif ColorSpace 65535 alone is insufficient. Require InteropIndex R03 as
well. Test both the direct JPEG and embedded JPEG paths. Sony ARW and Canon
CR3 JPEGs can lack their own color declaration. For these, inspect the RAW
parent's R03 or Canon Adobe RGB setting with ExifTool. A child ICC profile
takes precedence. Do not apply the JPEG rule to HEIF. P1001091.HIF has
R03 in EXIF but uses a BT.2020 HLG primary.


The same limit applies to matching embedded RAW JPEGs, Canon PQ grids and
primary HEIF, HSP and TIFF images. HEIF uses
the same reference selection as the whole frame, with full-size ColorSync
output for PQ/HLG. FFmpeg removes grid padding, converts to RGB, rotates
and crops without scaling for the selected SDR HEIF and HSP comparisons.
HSP uses its own HLG-to-sRGB conversion. A primary TIFF is oriented by
Pillow during load. Do not apply its EXIF transform a second time. The two Nikon files exercise the actual camera path alongside the synthetic
orientation and color controls. A shared system
decoder can confirm the displayed pixels but cannot independently establish
tone-mapping accuracy.

For a matched RAW and camera JPEG or HEIF, record this comparison only at
identical display dimensions. Differences in lens correction, sharpening or demosaicing
can change the local result. The whole-frame gate still applies. For an
embedded full delivery with a same-size companion, also compare the same
Metal patch against the actual RAW source. Require RGB and edge agreement
with the embedded JPEG or PQ tiles even if the companion already passed.
These results are `sourceMetalComparison`, `sourceMetalMAE` and
`sourceLumaEdge`. Preserve the separate companion measurements in
`metalComparison`, `metalMAE` and `referenceLumaEdge`. The
`metalLumaEdge` and `referenceLumaEdge` values measure mean absolute luma
differences between adjacent pixels along both axes. For matching primary and
embedded references with edge energy of at least 0.5, require at least
75% of the reference energy. The same-file audit applies this rule to
system RAW and LibRaw detail as well. This catches enlarged
previews whose low RGB error hides lost detail. Near-flat patches and
independently developed pairs do not use the ratio. A differently sized
companion sets `companionDimensionsDiffer`. When the viewer uses an embedded
JPEG at the exact delivered size, use that for the 1:1 check and retain
the companion for whole-frame color. Leave unavailable comparisons blank.

ExifTool supplies the independent EXIF fields. Make and model are required.
Compare ISO, capture time and the ExifTool display value for exposure time
when present. Use embedded XMP DateTimeOriginal for the inspector when
present and retain the EXIF clock for RAW pairs. Accept ISO or EXIF punctuation for the same capture time, keeping
offsets and fractional seconds significant. Allow 1% for displayed aperture and focal length and
0.05 mm for focal-length rounding.
The oriented visual reference is the primary JPEG or HEIF, or the largest by
byte length among PreviewImage, JpgFromRaw and Panasonic JpgFromRaw2. For DNG, compare
the qualified tags across IFDs as well. On a GR IV Monochrome the Pentax
MakerNotes preview has 720×480 pixels and the SubIFD1 preview has 6192×4128
pixels. Use the full-size image before applying orientation 8. For a listed RAW
pair, the matching camera file takes precedence, including the [EOS-1D X
Mark III HIF exposures](https://github.com/strukturag/libheif/issues/219).
Pairing checks both hashes, make, model, timestamp, ISO, aperture, shutter and EXIF orientation.
For Canon HDR-PQ CR3 files without a JPEG, [canon_pq.py](canon_pq.py)
reads the camera's [PRVW HEVC data](https://github.com/lclevy/canon_cr3/blob/master/heif.md)
and preserves the bitstream and color properties in a temporary HEIF wrapper.
Crop the decoded frame to the active area before applying EXIF orientation.
The wrapper never counts as a camera HIF. For DNGs with a default crop but
no embedded JPEG, the report explicitly identifies the ColorSync rendition.
It cannot establish a match to in-camera processing. Other missing RAW
references are flagged. Pillow handles orientation and
ICC conversion. PQ and HLG use
macOS sips with ColorSync to obtain an SDR sRGB reference. This can share OS
decoding components with the viewer. The aspect tolerance follows the media
engine's 1% rule. Canon CR2/CR3 crop dimensions, Nikon NEF CropArea and CropHiSpeed,
ARW FullImageSize, RW2 IFD0 crop bounds (falling back to Panasonic image dimensions),
RAF RawImageCroppedSize and DNG DefaultCropSize are checked separately when
available. When the embedded JPEG covers the uncropped frame, independently
map the RW2 crop relative to the IFD0 sensor borders or Canon CR3 AspectInfo
relative to the IFD0 dimensions before applying EXIF orientation. Already
cropped references and paired camera files retain their own framing.
A 32 × 32 whole-frame comparison checks position and color,
with per-channel mean absolute error limits of 3/255 for the preview and 8/255
for the smaller, often recompressed thumbnail. These checks do not establish
sensor development accuracy, native HDR output or physical screen calibration.

P50, P95 and maximum in milliseconds use successful reads only and exclude
controls. Each metric includes its sample count. The OS file cache may be warm
after checksum and reference reads. Repeat timings include decoding when there
is no cache hit. GPU readback, disk verification and reference generation are
outside the timed calls. The report flags the [preview budgets](../../docs/PERFORMANCE.md)
of 800 ms first and 150 ms repeat. Add `--enforce-budgets` to fail on overruns.
To apply local metadata or thumbnail limits, pass `--metadata-ms FIRST REPEAT`
or `--thumbnail-ms FIRST REPEAT` in milliseconds. Both options are independent
and off by default. The JSON records the limits in `budgetsMs` and per-file
violations in `overBudget`. Set thresholds for the target machine before
running the suite. The same `--enforce-budgets` flag makes them fail the run.
For complete full-resolution reports, [latency.py](latency.py) checks the
[local SSD P95 targets](../../docs/PERFORMANCE.md#camera-service-budgets).
Use the matching `--scope` of `all`, `public`, `representative` or `large`.
Pass multiple JSON paths to combine disjoint batches of the same release.
The union must match the scope exactly. Keep reruns separate so they cannot
replace a slow case. Controls are excluded. Duplicate or absent files, a changed hash, missing
timings or an unidentified release invalidate the report. Every complete
timing counts, including images that failed color checks. The latency exit
code is independent of the correctness exit code. The `large` run enforces
only the paged targets. Groups with fewer than 20 observations are descriptive.
JPEG and HEIF each have their own first-call limits in addition to the mixed
budgets. To repeat just one of these groups, use the following commands.
These two scopes require both attempts for all inputs in the group and check
the three first-call targets for that format and the three shared repeat
targets. They skip full-resolution timing. Use the full run for paged delivery.

```sh
for group in jpeg heif; do
    python tests/cameras/check.py --scope "$group" --enforce-budgets
    python tests/cameras/latency.py "tests/fixtures/cameras/$group.json" --scope "$group" --enforce
done
```

Report P50, P95, P99, maximum, slowest file and count over the target. Compare
the unrounded nearest-rank P95 against the limit. `pageMs` measures region
decode and tile preparation in traversal order. The first page including
development is timed separately. The remaining regions are neither cache-hit
timings nor measurements of interactive pan latency.

For each attempt, `previewStages` separates the time to resolve the preview
(`readyMs`) and prepare drawable pixels (`pixelsMs`). The first attempt may
include `media` with the backend, queue, decode and encode/write timings.
Backend timings overlap readiness, and source waiting may be included in
queue waiting. Do not sum those fields. A reused projection can retain
the first generation's counters, so the repeat omits backend timings.
Missing metrics remain blank in the CSV.

These service timings stop at drawable pixels. Use the real-window
`pnpm gpui:perf full` scenario for frame callbacks and full-resolution delivery.

For Sony SHIF primaries tagged limited range with nclx 1/13/5, the
[SDR reference](heif_sdr.py) requires external FFmpeg and ffprobe with HEIF tile
groups and xstack. It assembles the grid, crops the coded padding, expands
limited range with the BT.601 matrix and applies irot once. The report keeps
the Pillow/libheif disagreement in `pillowVsFFmpegMAE`. No comparison threshold
changes with the reference decoder. For the single-stream DC-S1RM2
sample, the container indicates limited range but the HEVC SPS signals
full range. Check a unique primary at camera dimensions and verify all
four VUI fields using FFmpeg's `trace_headers` bitstream filter before
decoding as full range. Record the disagreement with Pillow in the same
column. HLG and PQ still use ColorSync. Apply any residual orientation
on its PNG once. This includes portrait PQ and HLG files.

```sh
python tests/cameras/fetch.py heif
python tests/cameras/check.py --scope heif --full --enforce-budgets
```

## Real-camera direction checks

```sh
python tests/cameras/fetch.py directions
python tests/cameras/check.py --full --scope directions
python tests/cameras/matrix.py tests/fixtures/cameras/directions-full.json > tests/fixtures/cameras/directions-full.csv
```

The scope includes paired RAW and JPEG captures with EXIF 1 and 8 for all
seven brands, plus a third GR III exposure at 6. Paired companions inherit
the direction requirement and are each checked against ExifTool.
The remaining individual files include a real upside-down photo and HEIF
[container rotations](https://exiftool.org/TagNames/QuickTime.html)
0, 1 and 3. These are separate from EXIF 1, 3, 6 and 8. Missing values
cannot satisfy an explicit target, including zero rotation. Generated
controls cover reflections.

## Full-resolution checks

```sh
python tests/cameras/fetch.py detail
python tests/cameras/check.py --full --scope detail
python tests/cameras/matrix.py tests/fixtures/cameras/detail-full.json > tests/fixtures/cameras/detail-full.csv
```

To include every unpaired RAW and compression variant, allow for a long
serial run. The program prints each result immediately and writes the final
report after all checks, including failures.

```sh
python tests/cameras/check.py --full --scope all --system-raw
python tests/cameras/latency.py tests/fixtures/cameras/results-full.json --enforce > tests/fixtures/cameras/latency.csv
python tests/cameras/matrix.py tests/fixtures/cameras/results-full.json > tests/fixtures/cameras/coverage-full.csv
python tests/cameras/matrix.py --formats tests/fixtures/cameras/results-full.json > tests/fixtures/cameras/formats-full.csv
python tests/cameras/matrix.py --missing tests/fixtures/cameras/results-full.json > tests/fixtures/cameras/missing.csv
```

Use `--full` with any scope, pinned names or explicit files. The default
report gains a `-full` suffix. After the repeat preview the probe requests
the selected photo's full Loupe delivery with display sharpening off.
It checks tile bounds, opacity, overlaps and gaps while assembling an
independent CPU frame. GPUI renders the actual delivered tiles at 1:1.
Readback checks up to 512 × 384 pixels around the nearest central tile
boundaries. Single-tile axes use the center. The JSON includes the reported
delivery path, tile count and time through CPU assembly, excluding readback.
This timing is a diagnostic after warm-up, separate from first-frame latency.

For a second RAW comparison use `--full --system-raw`. Only a developed
artifact triggers it. The check reads the same original with sips, applies
the verified ARW or RW2 crop before PNG orientation and records
`fullSystemMAE` and `systemDifferences`. For RW2, first check the original
system dimensions so a scaled sensor strip cannot be mistaken for an active
frame. For HSP the same flag also measures the ColorSync conversion of
the verified HEVC primary, alongside the required FFmpeg comparison.
Both a 32 × 32 frame and a native crop use the same rewrapped HLG primary.
The wrapper omits orientation. Crop stored coordinates first, check that
the exported PNG is unrotated, then apply the original TIFF orientation once.
This is diagnostic because the decoder may be shared. The result never
changes the pass/fail outcome of the camera comparison.

The developed scope selects only the sensor deliveries. These commands also
verify the actual chroma sampling of the cached Sony full frame on macOS.

```sh
python tests/cameras/fetch.py developed
cargo test --locked -p oxy-media --lib core_image_full -- --include-ignored
python tests/cameras/check.py --scope developed --full --system-raw
```

For the native comparison, map the Metal region back into the stored
`systemMetalGrid` and record the left, top, right and bottom coordinates in
`systemMetalBox`. The sips crop must retain the expected orientation and size.
Compare after one orientation transform. Review `systemMetalMAE`,
`systemMetalLumaEdge` and `systemMetalDifferences` separately from the camera
values. A failed system export or a different native grid cannot supply a
matching patch. The command still exits nonzero for camera color failures.

### LibRaw fallback delivery

Three files have no matching native system reference on the test Mac.
For these [pinned grids](libraw.csv), independently develop with
[rawpy](https://pypi.org/project/rawpy/0.28.0/) and its bundled LibRaw.
Keep this optional package in the camera test environment. It is not an
application dependency. The following commands restore the three files
and run the fallback checks, including the ordinary camera comparisons.

```sh
uv pip install --only-binary :all: -r tests/cameras/requirements-rawpy.txt
python tests/cameras/fetch.py libraw
python tests/cameras/check.py --scope libraw --full --system-raw
python tests/cameras/matrix.py tests/fixtures/cameras/libraw-full.json > tests/fixtures/cameras/libraw-detail.csv
```

For a combined run add `--libraw-reference` to `--scope all --full --system-raw`.
The libraw scope enables it automatically. The probe requires the actual
LibRaw backend and the expected visible area, orientation and decoder margins.
Use `gamma=(2.4, 12.92)` in rawpy to check the sRGB transfer curve explicitly.
Selecting the output primaries alone leaves LibRaw's default BT.709 curve.
It obtains the crop origin and width/height from ExifTool. RAF stores top
before left and the visible grid already excludes six rows on the X-E3.
ARQ uses DefaultCropOrigin, NEF uses CropArea. No resize is permitted for
the native patch. Both `fullLibrawMAE` and `metalLibrawMAE` must stay at
or below 3/255 per channel. Preserve the separate system export diagnostics
and the camera verdict. The three current files still fail camera color.
A shared decoder family can check framing and delivery but cannot establish
the accuracy of the camera's rendering independently.

### Require native detail from the same file

Install the optional rawpy requirements above. Run each command even if an
earlier check reports differences. Keep the correctness, native detail and
latency exit codes separate.

```sh
d=tests/fixtures/cameras
python tests/cameras/check.py --scope all --full --system-raw --libraw-reference
python tests/cameras/evidence.py "$d/results-full.json" > "$d/same-file-native.csv"
python tests/cameras/rendering.py "$d/results-full.json" > "$d/rendering.csv"
python tests/cameras/latency.py "$d/results-full.json" --enforce > "$d/latency.csv"
```

[evidence.py](evidence.py) requires the full pinned manifest. It accepts
additional rechecks in order only for the same binary digest and input
hashes. Each replaces a whole record, including all errors. Never feed
overlapping runs to the latency gate. A paired capture can test the camera
look, but it cannot verify the actual decoded source. For embedded deliveries
that have a same-size companion, the probe also compares the Metal region to
the original embedded JPEG or PQ grid. Developed RAWs use the unscaled
ColorSync or LibRaw region. For HSP, FFmpeg remains the required reference.

The CSV keeps `patchStatus` separate from `cameraErrors`. Exit 0 means that
all patches passed, 1 indicates a failed comparison, and 2 indicates unusable
or missing evidence. One native patch per file does not establish equality
of every decoded pixel or the behavior of the physical display.

[rendering.py](rendering.py) independently checks delivery against the
requested rendering path. Require the same native detail and 3/255 color
limits at both scales. For RAW sensor output, verify the actual developer
and use ColorSync or a separate LibRaw build as appropriate. Check HSP
against the same HLG primary converted to sRGB by ColorSync. Keep the
strict camera and FFmpeg differences in separate columns. They can indicate
a visible change when zooming. A missing reference, failed GPU readback,
wrong frame, bad preview or loss of detail still prevents a pass.
These comparisons can share decoder code with the application.

### Inspector and offline report

```sh
d=tests/fixtures/cameras
python tests/cameras/capture.py --scope all --report "$d/all-metadata.json" > "$d/all-metadata.csv"
python tests/cameras/report.py "$d/results-full.json" "$d/all-metadata.json" > "$d/camera-report.html"
```

[capture.py](capture.py) reads the inspector twice per file in consecutive
batches of up to 128 photos per temporary profile. It verifies input and
binary hashes and compares the 16 capture fields where ExifTool supplies
independent values, including embedded XMP, Sony and Canon MakerNotes and
chroma sampling. Exposure compensation allows half a display rounding unit
(0.005 EV). The batch timings are separate from the isolated service budget.

Open the generated HTML locally. Both input files must cover the same full
manifest and release build. Filter by format, camera, validation result or
reference, change the timing attempt and select a file to inspect metadata,
sources, color differences and latency. Sorting and CSV export use the
filtered rows. The fixed performance table always uses the full run.
The report includes local metadata. Keep it with the ignored fixtures.
Add `--recheck "$d/heif.json"` to the report command for a separate
`--scope heif` run. The same option accepts a complete JPEG service run.
Repeat the option with distinct reports to compare preview P95s without
replacing any measurements in the full-run budgets.

### Very large native images

```sh
python tests/cameras/fetch.py large
cargo test --locked -p oxy-media --lib gfx_multi_restart_window_matches_sequential_decode -- --ignored
python tests/cameras/check.py --scope large --full
python tests/cameras/latency.py tests/fixtures/cameras/large-full.json --scope large --enforce
python tests/cameras/matrix.py tests/fixtures/cameras/large-full.json > tests/fixtures/cameras/large-full.csv
```

[large.csv](large.csv) pins exact upright dimensions (camera crop for RAW). JPEGs must also match the exact original size. The test visits all
4096 × 4096 regions, including partial edges, using the viewer's native
decoder and 1024-pixel tiles. It verifies each pixel on CPU, checks one Metal
readback per region and compares a whole-frame 32 × 32 summary with the
reference. The probe checks total page and tile counts. `firstPageMs`
measures the first top-left page. The full time is a serial scan of the
whole canvas excluding pixel checks and Metal readback. For interactive
latency use the real window test. RAW development precedes region decoding
and may still require a full sensor buffer. The GFX100RF Rust test additionally
requires the 4:2:2 restart index to be populated. It compares a region near
the bottom edge byte for byte with decoding from the start of the JPEG.

To refresh a per-photo CSV with selected full reruns, pass one or more
`--recheck` reports in chronological order. Each matching filename and
SHA-256 replaces the entire older case, including new failures. The
`report` column records the source. This view excludes generated controls
and rejects failed controls, missing inputs and unknown or changed files.
When the manifest grows, pass a separate full report with `--supplement`
for new inputs before applying rechecks. Each supplement must match the
current filename and SHA-256 in the manifest and cannot replace earlier
cases. Keep separate reports for performance comparisons across builds.

```sh
d=tests/fixtures/cameras
python tests/cameras/matrix.py "$d/results-full.json" --recheck "$d/large-full.json" > "$d/combined-full.csv"
```

### Verifying Quattro X3F and LUMIX HSP

```sh
python tests/cameras/fetch.py containers
python tests/cameras/check.py --scope containers --full
```

The download includes two paired Sigma JPEGs. X3F checks use ExifTool's
file dimensions and EXIF orientation independently of the embedded rendering.
For HSP compare the SDR preview and thumbnail with IFD2. The original HLG
image has a different transfer function. Full checks need **external**
`ffprobe` and `ffmpeg` on PATH with HEVC elementary stream support and the
scale filter's perceptual tone mapping (tested with 9.0.1). The application
does not invoke them for HSP. [The reference decoder](hsp.py) uses ExifTool
offsets and verifies the HEVC coded dimensions, 10-bit 4:2:0 sampling, limited
range, BT.2020 and HLG. It converts to sRGB before reducing the image to
32 × 32. Differences between ImageIO and FFmpeg tone mapping remain reportable
errors. The five HSP photographs have EXIF orientation 1. Rotation coverage
for this container relies on synthetic tests.

Check original pixel dimensions for JPEG, TIFF and HEIF. Compare the full
frame against the same oriented reference at 32 × 32, with a 3/255 limit
per channel. Different RAW development and camera processing can contribute
to differences. To catch rotation during an upgrade, also compare the preview
with full detail, even without an external reference. Flag a change of aspect
or a rotation/reflection that improves RGB error by both more than 2/255 and
more than 25%. This heuristic cannot establish orientation in uniform or
symmetric scenes. A successful readback only verifies the sampled region.
