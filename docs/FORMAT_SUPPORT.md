# Format Support

Tauri and GPUI list [video candidates](../crates/oxy-media/src/video/extensions.rs)
alongside photos, with silent static posters and a video filter. The dedicated
[video picker](../CONTRIBUTING.md#experimental-video-playback) also accepts
unknown suffixes. On Windows, posters and playback support files on accessible
UNC shares, including canonical `\\?\UNC\` paths. The media worker verifies the
opened file and supplies a read-only stream to libmpv for content probing.
Media URLs, external references, scripts, playlists and companion files
remain disabled. Video entries are read-only. They do not participate in photo
marking, XMP edits or face analysis. A same-stem photo retains its sidecar.

The [video LUT menu](tasks/video-lut-design.md) accepts one 3D `.cube`
at a time (UTF-8, 2–65 samples per edge, up to 32 MiB). It supports
`DOMAIN_MIN` and `DOMAIN_MAX`. 1D tables and combined shapers are unsupported.
Use a table matching the camera gamut and transfer function, with Rec.709
gamma 2.4 output. Tagged PQ and HLG inputs are mapped to SDR before sampling.
None restores normal playback. Photos, posters and original files are unchanged.

On Windows, libmpv renders to a D3D11 texture. DirectComposition places
it over the host window with a transparent cutout for the controls.
Playback allows up to 30 seconds for the first frame on a UNC
share. Local opening and seeking retain the 10-second limit. Poster requests
still time out after 8 seconds and leaving the player cancels playback.

The [video runtime](../3rdpart/video/README.md) loads private LGPL builds of libmpv 0.42.0,
libplacebo and FFmpeg
in process on macOS, Windows and Linux. Linux needs EGL and an X11 or XWayland window. Native Wayland
embedding is unavailable. The verified desktop is Apple silicon macOS.
Ubuntu 24.04 arm64 passed the poster and X11/EGL stage tests using Mesa software
rendering under Xvfb. Windows and Linux desktop installers and hardware
acceleration still require target-host verification.

The GPU path preserves the oriented raster and display aspect ratio.
It maps tagged PQ and HLG to 8-bit sRGB for SDR presentation. It does not
drive an HDR display in extended range. Limits include 16,384 pixels per
edge, 256 MiB per BGRA frame and the local GPU and decoder capabilities.
See the [tested matrix](research/2026-12-22-in-process-video.md) for 4K60 and 8K.

| Format | Discovery | Preview | Metadata read | Metadata write |
| --- | --- | --- | --- | --- |
| JPEG/JPG | Implemented | Original file in WebView; generated paths are not required | Unified native EXIF/XMP/IPTC/ICC/MakerNote reader; sidecar-first editable metadata | XMP sidecar by default; optional embedded sync through ExifTool |
| HEIF/HEIC/HIF | Implemented | On macOS, GPUI and Tauri load an embedded Sony HIF base up to 1664 px alongside full detail. GPUI uses ImageIO RGBA tiles on macOS and concurrent preview and full tiles on Windows/Linux. Tile sessions can persist a matching JPEG for warm loads | Unified native reader; `libheif-rs` item-table XMP extraction; Sony shooting focus location/frame | XMP sidecar by default; optional embedded sync through ExifTool |
| ARW/ARQ/CR2/CR3/NEF/NRW/DNG/RAF/RW2/ORF | Implemented | Bundled LibRaw 0.22.3 embedded preview; macOS then prefers ImageIO at 512 px and Core Image RAW at 4096/full before the alternate Apple backend and LibRaw development; Windows full development tries qualified WIC then LibRaw (optional system extension); Linux uses LibRaw | Unified native EXIF/XMP/IPTC/ICC/MakerNote reader; embedded XMP with adjacent sidecar override | Embedded XMP rating/color/flag read; adjacent XMP sidecar write and override |
| PNG/WebP | Implemented as secondary formats | Original file in WebView | Unified native EXIF/XMP/IPTC/ICC reader | XMP sidecar rating/color/flag |
| Sigma Quattro X3F 4.x | Camera JPEG | Full-size JPEG only when directory, section and JPEG dimensions agree. No Foveon development | EXIF in the camera rendering | RAW sidecar path |
| LUMIX HSP | Selected TIFF-based HLG photos | Camera SDR JPEG for thumbnail and preview. Full converts the verified Main 10 HLG primary to sRGB using ImageIO on macOS or bundled FFmpeg on Windows | TIFF EXIF | TIFF sidecar path |
| TIFF | Implemented as a secondary format | PNG thumbnail up to 512 px and native-size PNG for Full. Preview up to 1620 px uses PNG or a [verified Nikon camera JPEG](research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg). Portable RGB strip path for eligible large files. Otherwise ImageIO on macOS with portable raster fallback within budget | Unified native EXIF/XMP/IPTC/ICC reader | XMP sidecar rating/color/flag |

Nikon COOLPIX NRW and Sony Pixel Shift ARQ use the RAW reader. ARQ is a
composite. A successful preview does not verify the compositing process.
The [camera integration suite](../tests/cameras/README.md) records original
extensions. The X3F samples are from the sd Quattro H. The HSP samples
are from the DC-S1R and DC-S5. Windows verification covers the DC-S5.
Mirrored HSP primaries, different stream layouts and Linux Full are unqualified.
Crop metadata for Canon CR3, Panasonic RW2 and developed Sony ARW is applied
when the source frame and encoded dimensions establish the coordinate system.

Canon HDR PQ CR3 and Nikon HLG NEF can use a verified 10-bit HEVC preview
for thumbnails and previews. macOS uses ImageIO. On Windows, libheif decodes
10-bit 4:2:2 planes for Canon and 4:2:0 for Nikon. [Separate lookup tables](FFMPEG_PACKAGING.md)
map PQ and HLG to sRGB. Bundled FFmpeg handles the fallback. Each path produces
SDR sRGB. The viewer applies orientation once.
The tested Z8 strip covers only the preview. Full still develops the NEF,
with visible differences from the paired HIF.

Canon Full can use the separate PQ grid when its active dimensions match
the camera metadata. The grid remains an embedded picture. A request for
sensor development still uses the RAW pipeline. A failed probe or decode
leaves the ordinary RAW fallback available. Grid checks cover EOS-1D X
Mark III on both platforms and R5 Mark II and R8 on macOS.

On Windows, the viewer copies the active portion of each Canon grid row
directly into the RGB canvas. For HSP Full, it feeds the converted bitmap to
the JPEG encoder in bands of up to 32 rows. These [Full paths](research/2026-12-30-windows-browse.md#full-解码与缓冲)
keep the bundled converter and the sRGB profile.

For a 512 px HEIF thumbnail on macOS, ImageIO can decode a verified
associated picture from a Canon PQ, Nikon HLG, LUMIX or Fujifilm file.
The item must have known dimensions, orientation, color and association
with the primary. Invalid or ambiguous candidates fall back to the primary.
An associated image cannot supply native detail on this path.

On macOS a HEIF primary within the requested preview bound can retain
native detail when ImageIO explicitly decodes from the primary at its
native edge and both oriented dimensions match. This keeps small HDR
photos on the color-managed path. When a preview can serve as the full
primary, its JPEG cache uses full quality (95). Reduced previews keep
quality 90. Older v14 and v15 native primary previews no longer satisfy
cache requests. Embedded items and dedicated full decodes keep their
separate checks.

For Sony α7 V type 6 ARW the viewer can recover a camera-rendered JPEG
when the IFD2 payload dimensions match the active frame. This does not
decode the underlying sensor samples. A verified native frame can establish full detail when
the developer omits sensor margins. Supported layouts include SIGMA fp
CinemaDNG, selected ARW and NEF crops, GFX 50/100, X-Trans and packed
Bayer RAF, and LUMIX RW2. A D850 medium NEF with asymmetric vertical
margins also needs the independently tagged RAW center. The verified D6
medium layout uses the camera crop on a complete sensor grid.
The RAF path checks the FujiIFD grid, RAW strip, camera EXIF and LibRaw
canvas. X-Trans also requires the 6×6 filter pattern. For the compressed
X-E3 grid, the developed image starts six rows below the sensor origin.
For two X-T200 and X-T50 layouts, an inconsistent aspect tag alone cannot
justify cropping a verified 3:2 camera frame. Require the embedded JPEG
dimensions and sensor metadata to agree before using that frame. Other layouts retain
the usual detail requirement. For RW2 the second JPEG in IFD0 may provide
full detail. Sector padding stays outside the published JPEG.
A tiled Sony ARW with a proven IFD2 camera frame can use that JPEG at
its exact active dimensions. The verified four-channel ARQ layout removes
its sensor margins after development. See the
[active-frame checks](../tests/cameras/README.md) for coverage.

GPUI opens oversized single-scan JPEGs, including developed RAW JPEGs,
as native regions up to 4096 × 4096. The encoded dimensions must fit
16,384 pixels per side. Fit uses the base preview. When the visible area
is wider than a region, the center has native detail and an aligned
preview supplies the edges. Progressive and other multi-scan JPEGs
above the full-frame limit remain unsupported for native detail.

JPEGs without ICC can declare Adobe RGB via DCF (EXIF 65535 plus R03).
Use the declared source profile for thumbnails, native previews and Loupe,
including paged images. A Sony ARW or Canon CR3 camera JPEG without its own
declaration can inherit the camera's Adobe RGB setting. HEIF and HDR tracks
retain their own color signals. The LibRaw developer sets both sRGB primaries
and the sRGB transfer curve for outputs labeled sRGB. A developed RAW or an
HLG-to-SDR conversion can differ visibly from the camera JPEG.

RAW support follows bundled LibRaw 0.22.3. The code builds LibRaw from the
pinned source submodule and does not depend on a developer machine's system package.
The full RAW fixture matrix and Windows/Linux packaging validation remain part
of milestone RAW-1. Support depends on the camera and codec.

For the active photo, the media library shares mapped input across the native tag
parser, dimensions, preview and in-process decoding. JPEG MPF ranges and Sony
SHIF header probes retain their byte limits. Raster readers use independent
cursors. LibRaw, libheif, macOS ImageIO and Core Image RAW consume the mapped
bytes. The Apple adapters derive the RAW type identifier from the extension
to distinguish TIFF-based camera formats from ordinary TIFF images.
Windows WIC and external FFmpeg/ffprobe still take paths and can open
the source separately.

Explicit background analysis obtains frames through `AnalysisInputService` for
all discovered kinds: JPEG, RAW, HEIF/HIF, PNG, WebP and TIFF. This is a native
pixel delivery over the same per-format preparation used by generated display
artifacts. TIFF analysis uses the system/raster decoder. Alpha and ICC survive in
media pixels, with white compositing only at the model adapter.
The macOS ImageIO bridge draws into initialized storage with copy blending and
converts premultiplied channels back to straight RGBA before pixel delivery or
PNG encoding, so repeated transparent-image decodes retain the same alpha.
RAW requires
a qualified camera representation or bounded platform/LibRaw development; HEIF uses the existing
frame selector and platform backend order shared with loupe. Qualified auxiliary
images are preferred; otherwise FFmpeg scales the primary grid before pixel
delivery, with compatibility fallback. Decoder support and memory
admission can still fail explicitly. See the [input contract and measured camera
coverage](research/2026-09-28-analysis-media-input.md); implementation is not a
claim that every RAW camera or HEIF codec has been qualified on every platform.

All formats write rating/color/flag to adjacent XMP sidecars by default. A sidecar
overrides embedded XMP when both exist. Grid/filmstrip summaries read an existing
sidecar directly without waiting for native image metadata. Inspector/loupe reads
retain sidecar markings and keywords even when the embedded metadata reader fails;
the document retains that failure as a diagnostic and leaves capture fields absent.
Embedded reads use the in-process
`oxy-metadata-parser` crate. A configured ExifTool can serve as a background
compatibility fallback after a native parse error; installation is prompted
only when the user explicitly synchronizes into JPEG/HEIF/HIF. The desktop then
offers a pinned, checksum-verified managed download or an existing executable
path. `OXY_EXIFTOOL_PATH` and `PATH` remain deployment/development fallbacks.

Explicit embedded sync for `.hif` uses Sony Imaging Edge conventions only
when the leading `ftyp` box declares `SHIF` as a major or compatible brand.
The same bounded check qualifies the direct XMP reader and Sony preview
rules. Sony writes use compact XMP, lowercase colors and explicit `0` and
`None` for cleared ratings and labels. Other HIFs use the usual XMP spelling
and remove cleared fields. Sidecar edits are unchanged.

The shared metadata service also reads and patches Dublin Core title,
description, creator and rights in adjacent XMP. Localized edits target
`x-default` and creator edits target the first author. Other languages and
additional authors are preserved. These fields do not trigger embedded sync.
For full RAW development, a backend that fails the native-detail requirement
yields to the next decoder before cache publication.

Inspector capture fields prefer corresponding adjacent XMP values, then
embedded XMP, then EXIF/MakerNotes. This includes aperture, exposure time, focal
length, ISO, exposure compensation, capture time, camera/lens names, and Camera
Raw temperature/tint. A sidecar containing only rating/color/flag does not clear
the other capture fields. Camera Raw tint is displayed as its signed numeric
value, independently of camera MakerNote tint scales.

Sony MakerNote 0xB022 uses a signed green/magenta correction even when
stored as an unsigned LONG. All bits set in the adjacent color temperature
field still means unavailable. Lens names are trimmed and blank EXIF values
do not create a lens label. Capture and autofocus readers share the
embedded EXIF make from `metadata/vendor.rs`. An XMP make can change the
displayed name without selecting a different MakerNote reader. A standalone
Sony focus location is accepted when the EXIF make is missing. A conflicting
make prevents that fallback. Older cached metadata is refreshed on demand
using interpretation version 3. Sidecar precedence is unchanged.

The parser is an image-only fork of SiftX pinned at the provenance recorded in
`crates/oxy-metadata-parser/UPSTREAM.md`. Its stable OxyViewer facade retains
normalized fields, raw namespace/name/value tags, and diagnostics so new file
formats and MakerNotes do not require frontend or IPC changes.

Sony HIF summary markings use a bounded read of the primary image's XMP item
when the container layout is recognized. Other layouts and full metadata
details use the general native reader. Adjacent XMP retains precedence.

For supported Sony ARW, JPEG, and HEIF/HIF files, the loupe can show the
shooting focus location from MakerNote tag `FocusLocation` as a green frame
with a center marker. The exact `FocusFrameSize` is used when present. The
button preference persists; `F` toggles it and holding `Alt` temporarily
reverses it. The overlay remains attached to the image while zooming and
panning. Mapping uses the decoded preview's actual dimensions: matching aspect
ratios map directly, a full developed RAW may expand around an in-camera crop, and otherwise a
conservative centered-crop fallback prevents blindly applying capture
coordinates to a differently shaped preview. A dashed frame indicates an
estimated size when only the exact focus center is recorded. This behavior follows
[Sony Imaging Edge Viewer's focus-frame model](https://support.d-imaging.sony.co.jp/app/imagingedge/en/instruction/2_1_viewer_display.php): show the shooting focus frame in green only when supported capture metadata exists.

Sony ARW and HEIF/HIF files carry the burst values used for grid grouping:
MakerNote `ReleaseMode` (`0 = Normal`, `2 = Continuous`, `5 = Exposure
Bracketing`, `6 = White Balance Bracketing`, `8 = DRO Bracketing`) and
`SequenceNumber` (1-based index inside a burst; `0` marks a single shot).
Both survive the HIF container, so ARW and HIF group identically. Runs are
detected in `oxy_domain::group_bursts`: the index must increase by one and the
timestamps stay within 10 seconds, so a counter reset, a long pause or a
bracketing drive mode ends a run. The grid collapses each run to its first
frame with a `×N` badge; clicking the badge expands it in place.

Custom hierarchical tags use the Lightroom-compatible
`lr:hierarchicalSubject` path syntax (`parent|child`) together with leaf values
in `dc:subject`. Adjacent XMP sidecar keywords and hierarchical paths reconcile
into SQLite during background summary reads as well as inspection. Discovered
sidecars are admitted in batches after folder pages render, with lower priority
than visible and selected metadata. Changed imports notify the UI to refresh tag
vocabulary, affected assignments and active tag filters; unchanged imports emit
no tag-change event. Embedded image keywords remain read-only:
the UI deduplicates values also present in the sidecar and renders embedded-only
values as muted tags. A pending database-to-sidecar write temporarily blocks the
reverse import so stale XML cannot restore a just-deleted tag. Sidecars remain the
primary write target; explicit embedded sync copies both arrays into supported
JPEG/HEIF/HIF files through ExifTool.

Native XMP keyword arrays retain exact members, including commas and duplicate
values, instead of splitting their display text.

The folder context menu can write sidecars into every eligible JPEG/HEIF/HIF
in that directory, across all pages and independently of the current selection
or filters. It excludes subfolders, RAW, other formats and files without an XMP
sidecar. The dialog offers ExifTool setup when needed, reports progress and
per-file failures, unchanged and skipped counts. One core batch owns a reusable
pool of at most two ExifTool sessions and continues after confirmed file errors
without retrying them. Each session executes one file at a time; completion order
can differ from input order. Paths resolving to an already admitted canonical
target are skipped, retaining the first path's sidecar choice. Distinct entries
with the same filesystem identity (hard links/case aliases) retain their own
sidecars and execute in input order, without overlapping their writes.
It compares the sidecar with native embedded values before writing; equal values
leave the original bytes and timestamps untouched. Keyword arrays are replaced
or cleared, including Unicode and comma-containing values, rather than appended.
Loss of a writer's reply marks that file uncertain and stops new admission;
other in-flight writes finish and retain their results. Remaining files stay
unattempted; uncertain writes are never replayed automatically.
Cancellation waits for in-flight native operations and stops subsequent writes;
completed writes remain applied. Updated or uncertain files invalidate only their
own metadata, and background summary refresh admission is batched. Newline or
non-Unicode arguments use the regular argv transport instead of the line protocol.

Both the folder dialog and inspector ExifTool prompt offer **Check again** after
manual installation. Each check probes the provider again, including the running
process's PATH, and continues the pending write only when the probe succeeds.
An unsuccessful check keeps the prompt open and does not start a download or
write. New PATH entries may require restarting OxyViewer; selecting the executable
directly remains available.

HEIF decoding uses libheif through `libheif-rs`; release packages must include a
working HEVC decoder, which the pinned FFmpeg libraries provide on macOS/Linux
and libde265 provides on Windows. libheif, libde265 and FFmpeg LGPL distribution
and relinking obligations, plus HEVC patent/licensing requirements, must be
checked per release platform. LittleCMS performs ICC conversion and is linked
statically under its MIT license.

Every platform pins [libheif 1.23.7](https://github.com/strukturag/libheif/releases/tag/v1.23.7).
The Rust test suite checks the linked version and verifies that the Windows
build has the libde265 decoder. macOS and Linux build the
pinned libheif source with `WITH_FFMPEG_DECODER=ON` and link it statically
against the pinned FFmpeg libraries through `pnpm native:prepare`, so HEVC
decoding does not depend on a host codec. Windows takes the same libheif version
from a checked-out vcpkg revision of the curated registry, where HEVC decoding
comes from libde265 1.1.3 instead; it is not linked against FFmpeg.
