# Performance Budgets

Reference budgets are measured on a local SSD with a release build. The
end-to-end regression harness that enforces these budgets is described in
[PERF_E2E.md](PERF_E2E.md) and run via `pnpm perf:e2e`.

| Interaction | Target |
| --- | --- |
| First page from a 100k-file directory | Begin rendering within 300 ms |
| Warm cached loupe preview | Under 150 ms |
| Cold selected-image preview | Under 800 ms |
| RAW 100% display fidelity | Same-file paired capture; mean RGB within 3/255 per channel and no visible detail loss |
| Full-resolution RAW development | Measured separately; preview remains visible |
| Search/filter response over loaded page | Under one animation frame |
| Main-thread scroll work | No long task above 50 ms |

For unfiltered folders, each immutable snapshot retains one sorted index.
Measure repeated page reads separately from directory enumeration and the
first visible page. The [paging probe](architecture/02-folder-browsing.md#6-查询排序与-cursor-分页)
compares cached reads with sorting the same snapshot again. For the
[cold enumeration measurements](research/2026-12-22-snapshot-paging.md#第三轮目录枚举),
report the first run and the slowest run alongside medians. Clearing the app
profile leaves the OS filesystem cache in place.

For [on-demand attributes](research/2026-12-22-snapshot-paging.md#第四轮按页加载属性),
record the first page with an empty application profile and separately after
remounting the test volume. Check membership, page size and snapshot source.
Name enumeration and global sorting still precede the first page. Attribute
timing covers the requested page on this path. Full macOS scans include bulk
attribute reads in enumeration. Background completion and persistence finish
later and are outside the first-frame measurement.

GPUI has a separate [Release measurement and GPU readback procedure](research/2026-12-14-gpui-quality.md).
Frame callbacks measure application progress. GPU readback checks the rendered
pixels at simulated device scales. Neither measures physical display latency.

The [camera regression suite](../tests/cameras/README.md) checks real RAW,
camera JPEG and HIF inputs through Core and GPUI. It records inspector,
thumbnail and Loupe preview latency separately, validates orientation and
color against external decoders, and reads back pixels from Metal.
Use `--scope hdr --full --system-raw` for embedded PQ/HLG and the paired
HIF controls. Camera color and OS development are reported separately.
Use `--scope embedded --full` for RAWs whose camera JPEG can be compared
directly with the GPU at 1:1, including shots with a selected crop.
Use `--scope developed --full --system-raw` to compare sensor deliveries
against the system RAW developer at both whole-frame and native resolution.
When a native system grid is unavailable, the [same-file audit](../tests/cameras/README.md#require-native-detail-from-the-same-file)
checks three pinned LibRaw deliveries against a separate LibRaw build.
On macOS, Core Image encodes full-size RAW artifacts at maximum quality
to preserve chroma detail. Budget for larger cache entries and measure
warm reads separately. Thumbnail and preview quality settings are unchanged.
Use `--scope previews` to omit equivalent base-preview cases or
`--scope representative --full` to keep distinct full-resolution modes.
Use `--full --scope detail` to check full-resolution tile coverage, seam
pixels and orientation changes between preview and detail. For native images
over 64 Mi pixels use `--full --scope large`. This measures both the first
page and the exhaustive scan. The window test measures a center-to-corner
pan for oversized images. Use `--full --scope all`
for the complete local manifest. See the [camera measurements](research/2026-12-24-camera-integration.md)
for sample counts, backend differences, and known failures.

For video seeking, use the [native playback probes](../CONTRIBUTING.md#experimental-video-playback)
with a release host and the packaged libraries. The timeline reflects the accepted target immediately.
The playback worker coalesces pending seeks and can replace an in-progress seek after
libmpv signals its start. Only a restart for the new timeline can resume frame
delivery. Measure from the last request to the first matching surface, then
check that playback advances. Discarded render updates skip libmpv's
presentation wait. Delivered frames still use normal timing. On macOS,
[check the frame number](PERF_E2E.md#macos-视频定位短测) separately from
timing the seek. The [video target](tasks/video-playback-plan.md)
of 500 ms P95 is for a visible frame on 1080p30 footage with keyframes at most
two seconds apart. Surface arrival alone cannot establish that result.

For [LUT switching](tasks/video-lut-design.md), compare None and a 33³
table on the same paused frame. Check GPU readback separately from controller
acknowledgement time. Neither measures time to visible presentation. Inspect
the live controls with a long filename and verify the playback clock still
advances when changing the table during playback.

For video switching, run `native_gallery_switch` with two clips on the
target volume. Separate the first open in each process from subsequent
switches. Record cache conditions and whether read latency was simulated.
Time to the first native frame excludes the temporary filmstrip poster.
Check rapid changes in the running gallery for the correct poster, final
selection, muted playback and continued progress after unmuting.

GPUI highlights the requested directory immediately. Two readers share one
replaceable pending page so a slow listing can be superseded. Readers use the
Core directory snapshot and prepare the queue change without applying it.
Only the latest successful navigation changes the media and tree queues and
replaces the current page. File actions continue to use the committed page.
If [navigation fails during paging](research/2026-12-29-grid-work.md#interrupted-gpui-paging),
the committed folder resumes at its first gap with the current viewport
still eligible for priority. A previously failed page keeps its explicit
retry. Late replies from superseded readers cannot advance either cursor.
A cached first page can precede background validation. When the listing
changes, the GPUI grid reloads from the new snapshot for the matching
session and directory, even if validation finished before the page arrived.
An unchanged listing keeps the displayed grid and its thumbnails.

On [Windows NTFS](research/2026-12-30-windows-browse.md#ntfs-十万文件首屏与退出复测),
prepare the directory prefix once and retain the enumerated attributes
instead of the full directory record. With 100,000 small PNG files, the
GPUI first-frame P95 fell from 311.18 to 176.79 ms across 30 launches
per build with tracing and resource sampling disabled on both builds.
The test retained the system file cache. Removable and network volumes
require their own measurements.

A fresh grid starts up to four thumbnails before its first layout. The virtual
list takes over priority once the visible range is known.
Only rows reaching prepaint report the viewport. Measuring the first
row cannot change scheduling. While the entire requested viewport
[awaits a snapshot page](research/2026-12-29-grid-work.md#capacity-for-a-missing-viewport),
GPUI lets old reads finish and admits one background reader at a time.
A new selection can still take the next free slot. Any loaded visible
photo, a page error or a return to loaded rows restores normal admission.

In GPUI, a grid selection requests details immediately and defers large-image
decoding until Loupe opens. The inspector keeps its fields in place and shows
file information from the page. Only its loading indicator waits 120 ms.
Visible grid and filmstrip summaries take priority over background batches.
When only offscreen thumbnails finish, an idle metadata reader resumes
at a batch of 32 or the end of the loaded prefix, including a partial
last batch. This does not require a scroll or repaint for each thumbnail.
When Core has more than 32 paths [waiting for a metadata reader](research/2026-12-30-gpui-delivery.md#summary-reads-awaiting-a-worker),
GPUI pauses the next sequential batch until the queue falls to 32.
Visible items, selection, retries and local filters that need marks can
still request their data. [Indexed pages](research/2026-12-30-gpui-delivery.md#filters-applied-by-the-catalog)
already have their matches. Sequential warming also skips paths covered
by a retry after a scan. The [tag vocabulary and picker order](research/2026-12-30-gpui-delivery.md#reusing-a-vocabulary-between-batches)
can be shared across batches on the same unchanged read-only connection.
Each batch still reads its own assignments and embedded versions.

Selecting an unloaded grid or filmstrip photo puts its thumbnail first, even
before layout reports the new viewport. A temporary Loupe priority applies
only to that thumbnail. Queued work is promoted in place and active reads
can finish. With all four slots occupied, one request yields, preferring an
offscreen photo. The latest selection gets the next free slot. Cancelled
thumbnails remain eligible for retry without rewinding the folder cursor.
Other requests cover the visible range, then one grid row or two filmstrip
neighbors on each side. During [grid motion](research/2026-12-29-grid-work.md#distinguishing-grid-jumps-from-sustained-motion)
GPUI checks the leading side first and extends it to one visible range
at low speed. [Pending thumbnails](research/2026-12-29-grid-work.md#ending-a-slow-scroll)
follow the new range even with all four slots occupied. A slow scroll
can leave one wakeup for the end of its 150 ms prediction if requests
outside the resting margin still have nearby priority. Background work
prefers matching photos within the
contiguous loaded prefix, including collapsed burst members. Even a filter
with no results keeps warming the folder as pages arrive.
Once [all loaded photo slots have completed](research/2026-12-29-grid-work.md#warm-grid-prepaint),
prepaint skips motion sampling and thumbnail scheduling. It still
reports the viewport, requests more pages and updates metadata.
See the [rapid selection measurements](research/2026-12-15-gpui-navigation.md#快速切换未加载的缩略图).

The WebView ranks eligible mounted cards before removing retained
thumbnail paths from the schedule. This preserves order around a cached
selection and the loupe's own priority. A single invalidation restores
the missing path. When scrolling reverses before dispatch, an identical
schedule can be skipped once Core has acknowledged it. See the
[partial-cache replay](research/2026-12-29-grid-work.md#partially-retained-viewports).

During [grid jumps](research/2026-12-29-grid-work.md#grid-jumps-and-trailing-thumbnail-subscriptions)
the WebView keeps all overscan rows mounted. New cards can request thumbnails
immediately ahead of the viewport and up to one viewport plus one row behind.
A single step of four or more viewports applies the same limit on both
sides until the next ordinary move or stop. Only offscreen ranks favor
the leading side, by one viewport at low speed and one row otherwise.
[Native priorities](research/2026-12-29-grid-work.md#admitted-grid-cards-and-native-priorities)
follow these same admission limits. The active card and existing
subscribers stay eligible. Reversal opens the
new leading side immediately and stopping enables every mounted row.
Deferred cards can show retained images without taking ownership of the
folder warmer's transfer.

During [filmstrip jumps](research/2026-12-29-grid-work.md#filmstrip-jumps-and-reversals)
of four or more viewports, the WebView defers the two farthest new
leading cards and keeps all twelve trailing cards available for a reversal.
GPUI samples horizontal motion for nearby scheduling and resets direction
on automatic centering and transitions between the grid and filmstrip.

The sequential folder warmer submits its own background requests. A shared
foreground thumbnail with only a background subscriber left gets a temporary
preload priority until it finishes, is cancelled or regains a foreground reader.
When tag presence restricts metadata batches, the WebView completes the
matching list before warming other files from unfiltered pages. Distant
viewport pages and sequential pages retain separate identities. Both
thumbnail and sidecar warming [resume at the first changed page](research/2026-12-29-grid-work.md#keeping-the-sequential-prefix-across-jumps)
if already visited.

On a folder change, the WebView detaches the old images immediately.
Only encoded Blob URLs can wait for retirement, up to 4,096 URLs and
[16 MiB total](research/2026-12-29-grid-work.md#foreground-frame-after-retiring-urls).
Excess URLs are revoked synchronously. Hidden pages and
cache pressure drain the queue. For memory comparisons, keep [process
RSS and decoded image counts](research/2026-12-29-grid-work.md#web-content-memory-over-twenty-switches)
separate.

GPUI reads filmstrip labels from the same tag summaries as the inspector.
[Each batch](research/2026-12-29-grid-work.md#one-tag-snapshot-per-gpui-batch)
reads global picker usage once alongside ordered assignment IDs and embedded
versions in one read snapshot. [Rows already in a metadata batch](research/2026-12-29-gpui-stages.md#overlapping-summary-requests)
leave the tag refresh queue before dispatch. Edits during the read can
queue them again. The next batch checks usage again. Receiving the
same Ready projection through both the inbox and batch reply invalidates
selection statistics only once. On a cache miss, the status count and
inspector [intersect the selection with the filtered list](research/2026-12-31-gpui-revisions.md#filtered-selections)
by iterating the smaller set. Counting alone skips tag aggregation.
[Scanning another directory](research/2026-12-29-grid-work.md#scanning-a-different-folder)
refreshes global tag counts without restarting the active non-recursive
snapshot's metadata pass. Same-directory scans, unknown scope, cross-folder
views and a full set of pending scan directories keep the full refresh.
A committed assignment updates the affected photos without reloading camera
details or prefetching neighbors. The XMP indicator stays in the inspector
header.

After the undo window, successful photo deletion in a fully loaded folder or
loose file list retires the hidden slots in place, retaining the other
thumbnails, selection and viewport. A partial failure, invalidated paging
cursor or indexed tag query can still require a fresh listing. When burst
grouping is off, single-photo removal and undo use binary search in the
visible order. Moving the remaining indices still costs a vector tail copy.
With grouping on, [later burst pages](research/2026-12-30-gpui-browse-checks.md#updating-the-grid-after-a-burst-page)
only filter the open run and new indices. A 64-item update among 100,000
loaded indices took a median 0.016 ms versus 1.390 ms for a full pass in
an isolated Release check. This excludes burst detection and painting.

GPUI virtualizes the horizontal filmstrip using a fixed thumbnail width and
gap snapped to device pixels. The scroll offset and viewport determine the
visible range directly, with one extra item at the trailing edge. Appending a
page or removing a photo does not rebuild per-photo sizes or offsets.

Core reserves one metadata worker for selected requests. A second worker takes
the highest priority available, so at most one background read can be active.
Both share the same priority queue, promotion, per-path gates and invalidation.

GPUI and Tauri keep a lazy `MediaReadScope` for the current photo. The
inspector, burst reader, thumbnail, preview and in-process full decoder share
one read-only mapping per path and file version. The first consumer opens
the file and records its handle identity. Subsequent consumers validate the
version and reuse the mapping and parsed tags. Cache hits can skip the open.
The selection and active readers own the input. The registry holds weak
references. Tauri releases its selection on deselection and ignores stale
selection messages. Protocol responses still reserve space before copying
original bytes and check the revision before delivery.

On Unix, read-only media and XMP validation uses stat including device, inode,
length and nanosecond modification time. Windows keeps handle checks. File
actions retain their original handle-based proofs. The `media_opens` counter
measures shared input opens for a selection. It excludes independent XMP,
cache files, WIC and external FFmpeg processes. One mapping can fault in
multiple pages over SMB. See the [RAW inspector measurements](research/2026-12-15-gpui-raw-inspector.md)
and [mixed-format checks](research/2026-12-15-media-selection.md).

JPEG thumbnails up to 512 px from libjpeg use a [single RGB float scanline](research/2026-12-29-grid-work.md#scanline-jpeg-thumbnails)
for the intermediate Triangle pass. The worker checks for cancellation
on each output row. Conversion reservations and the larger analysis
resize path are unchanged.

After selected details arrive, a single background reader preloads up to two
more photos in browsing order, respecting filters, collapsed grid bursts and the
predecode setting (zero disables it). Selection changes replace queued work.
Core revalidates source and sidecar identity before serving a warmed entry.
Loupe starts preview and inspector reads independently on selection changes.
Core captures the selected preview request before filesystem access. Two
preview workers share one replaceable pending request so the latest photo can
start while one stale native call finishes. If both are busy, only the newest
selection waits. Media checks for cancellation between decode, orientation,
resize and color conversion. Full-resolution tile delivery still has one
consumer. See the [Loupe switch measurements](research/2026-12-15-gpui-navigation.md#单图模式快速切换).
Loupe uses the selected thumbnail for pan and zoom while the preview loads.
Zoom steps entered before the first drawable are relative to Fit. A selection
change resets that intent and rejects late results from both requests.
The preview-only probe still measures the stable decoded preview. In a full
HEIF run, Core admits both requests together. On macOS, GPUI and Tauri reuse a
grid thumbnail and request an associated HEIF image (up to 2048 px) alongside
Full. On a direct open, Core also requests a thumbnail until the first successful
embedded decode. After that it requests a missing thumbnail only if the embedded
read fails. The temporary base never satisfies a 4096 px Preview. Neighbor reads
only predecode matching HEIF cache entries. The HEIF probe records cold and
warm selections separately in each run.

The macOS [ImageIO RGBA decoder](research/2026-12-30-gpui-delivery.md#drawing-into-the-final-rgba-buffer)
checks the transformed dimensions and cancellation before borrowing
the final Rust allocation. A 7,008 × 4,672 image avoids a second
130,965,504-byte raster at the native boundary. Both hosts use this
decoder. ImageIO's own working memory remains separate.

On macOS, GPUI can [share the sharpened HEIF frame](research/2026-12-29-heif-delivery.md#sharing-the-metal-display-frame)
between the native tile consumer and the delayed Display cache writer.
After successful whole-frame Metal sharpening, publish regions of that
immutable frame. Each region is taken once and copied to BGRA on the
consumer. The frame must match the declared layout and fit the existing
256 MiB assembly limit. Per-tile sharpening, unsharpened sessions, other
layouts and WebView reads keep separate tile payloads. The GPUI queue
still holds at most 24 MiB of pending pixel data.
On a Loupe reset or window close, GPUI [closes the old Full channel](research/2026-12-31-gpui-revisions.md#pending-full-tiles)
and discards its queued updates before the pending receive task runs.
Already drawn tiles follow the existing texture retirement path.
On [Windows](research/2026-12-30-windows-browse.md), FFmpeg can publish JPEG
grid cells larger than the nominal 1024 px tile. GPUI lowers the slot count
to fit the largest cell seen in the session. A cell larger than the entire
queue budget is split into display tiles before delivery.
For unsharpened native RGBA crops on [macOS](research/2026-12-30-gpui-delivery.md#reusing-each-unsharpened-hif-crop)
and [Windows](research/2026-12-30-windows-browse.md#hif-底图与缓存),
the producer still crops independent regions. An exclusive reader converts
the original vector to BGRA in place. Keep RGBA unchanged for shared readers.
A cancelled native session [drops all unread payloads](research/2026-12-30-gpui-cancel.md#unread-heif-tiles).
A successful delayed write returns its path for cache maintenance.
When a selection changes during the dwell, the [Full worker can exit](research/2026-12-30-gpui-cancel.md#storage-replay)
without a second display lookup. The next display still validates the
revision and acquires a fresh lease.

In the WebView, partial HEIF tiles can appear over a preview with matching
display dimensions. A late preview with conflicting dimensions hides those
tiles before paint unless an aligned native base already covers the frame.
When replacing a stale cached image, keep its dimensions until the replacement
can cover the frame. See the [late-preview checks](research/2026-12-29-loupe-pan.md#late-heif-preview).
When a WebView Space command can use the image dimensions before metadata
arrives, it sets the scale immediately and [centers the shooting focus once](research/2026-12-29-loupe-pan.md#webview-space-with-late-metadata)
when available. Panning, choosing another zoom or changing the source
supersedes the pending focus adjustment.
Loupe and Inspector share a details query keyed by photo ID and the same
source fields used for render requests. A change to the path, kind, size
or modification time separates [late details from a replaced file](research/2026-12-29-loupe-pan.md#camera-details-after-replacing-a-file).
Metadata invalidation by photo ID still covers all revisions.

On Windows, GPUI uses its preview worker to decode a matching HEIF
medium item alongside Full. A missing or unusable item or failed Full triggers
the regular Preview path. Report the base raster size with frame timings
because the embedded image and the 4096 px Preview provide different detail.
Measure from selection through full delivery and keep those timings separate
from older runs that started after preview. See the [HEIF window and service
measurements](research/2026-12-15-gpui-heif.md).

Windows GPUI Release on 2026-12-22 used `pnpm gpui:perf heif 2 tests/fixtures/DSC00449.HIF`
with sharpening both on and off. Each process opened the same local file twice
with a temporary profile. The OS file cache was left intact. Baseline ranges
cover one run per setting, updated ranges cover two. Times are application
frame callbacks in milliseconds, measured from selection.

| Layer | Cold | Warm |
| --- | ---: | ---: |
| Previous 2731 × 4096 preview | 1365–1531 | 341–404 |
| Embedded 1080 × 1616 base | 138–146 | 124–132 |
| Previous 4672 × 7008 full image | 1400–1566 | 765–1126 |
| Updated 4672 × 7008 full image | 666–719 | 346–368 |

The base met the 800 ms cold and 150 ms warm preview budgets on this file.
The full image still took longer than 150 ms when warm. With the SHIF brand
removed from a test copy, the regular preview took 1488 ms cold. This sample
does not establish latency for other cameras, network volumes or physical display.

An additional Windows Release check used three local 5344 × 9504 portrait
HIFs in the same order with a fresh profile per executable. These 16:9
captures contain a padded 160 × 120 JPEG and a 1920 × 1080 associated image.
The old 1664 px limit skipped that image. The previous 2303 × 4096 preview
arrived in 1445–1466 ms. The 1080 × 1920 base took 139–166 ms and Full took
826–986 ms (previously 1480–1501 ms). The small grid image can appear earlier
and is excluded from these timings. These are single-pass ranges, with the OS
cache intact and concurrent build activity.

The standard `pnpm gpui:perf heif 1 <file>` run used a two-second dwell.
Ranges below cover plain and sharpened output, one cold/warm pair each.

| Upright canvas | Cold base | Warm base | Cold Full | Cached Full |
| --- | ---: | ---: | ---: | ---: |
| 5344 × 9504 | 143–155 ms | 128–136 ms | 730–749 ms | 531–540 ms |
| 4672 × 7008 | 127–139 ms | 125–130 ms | 665–675 ms | 332–345 ms |

Both base sizes met the cold and warm preview budgets. The larger canvas
exceeded the 256 MiB coefficient limit. In a separate unsharpened trial its
pixel fallback took 595 ms to assemble and encode with libjpeg-turbo, down
from 1857 ms with the previous pixel encoder. Both canvas sizes hit the Full
cache on the second selection and drained all leases and reads. An 80-item
HIF scroll run measured 7.34 ms p95 and 7.53 ms maximum with zero errors or
duplicate requests.

A separate two-pass GPUI full-view loop opened six local files in sequence.
Both HIFs used the temporary base (125–133 ms). The two JPEGs took 583–778 ms,
CR3 took 395–416 ms and ARW took 376–383 ms to deliver a 4096 px preview.
All 12 selections delivered Full with at most one shared media open each.
The repeat JPEG and RAW previews exceeded 150 ms, with most time spent
preparing pixels. A second loop through six files does not guarantee a warm
decoded image. The HEIF base timings do not apply to these other paths.

**Repeated JPEG, RAW and HEIF selections in GPUI**

The foreground preview and directional predecode share a 256 MiB CPU pixel
budget. When a prefetched Full awaits validation for the selected path, GPUI
may skip caching its fitted copy to keep that Full and previous visits within
the budget. The fitted frame still displays. GPUI checks known neighbor dimensions
against the remaining bytes before requesting Full. After each neighbor read,
GPUI [checks the generation and delivered dimensions](research/2026-12-29-grid-work.md#checking-every-neighbor-after-the-read)
against the current balance before decoding. The nearest neighbor costs
four bytes per pixel for admission. More distant JPEGs require seven bytes
per pixel plus the compressed buffer capacity. After decoding, every
[distant RGB conversion](research/2026-12-30-gpui-neighbors.md#rgb-memory-during-predecode)
must fit both actual buffer capacities and all BGRA tiles before each
tile is allocated. Unknown-cost RAW and TIFF neighbors, and
all HEIF neighbors, require an existing matching artifact. A selection or
cache generation change fences late work. HEIF reuse requires a satisfied
Preview of the primary image covering the entire frame. Temporary embedded
bases and HEIF Full images are excluded. Opaque frames retain
three bytes per pixel in BGR order. Frames with any transparency retain all
four channels. Seven 4096 × 2731 frames plus a 1920 × 1280 frame use about
231 MiB when opaque. The cache holds at most 16 entries. The displayed
image, temporary buffers, Full tiles and GPU textures have separate lifetimes.
Grid thumbnails are independent.

On macOS and [Windows](research/2026-12-30-windows-browse.md),
[memory pressure](research/2026-12-29-gpui-window.md#memory-pressure-during-a-photo-comparison)
restricts new predecodes to the nearest position. Critical pressure caps that
candidate at 128 MiB of retained pixels and pauses new fitted copies. GPUI
[rechecks that ceiling](research/2026-12-29-gpui-pressure.md#pressure-during-a-neighbor-read)
before submitting a neighbor, at file copy boundaries and at cooperative
decode checkpoints. Warning and critical events wake the neighbor worker
to [withdraw a distant RAW subscription](research/2026-12-29-gpui-pressure.md#withdrawing-a-distant-upgrade-at-warning)
after an interim reply. Only critical pressure also trims unused neighbors
and recent previews. A foreground load can retry the trim. It keeps the selected preview
and can retain the latest pair for comparisons if both fit in 128 MiB.
An in-flight handoff to the
selected Full keeps its original budget. Once pressure returns to normal,
the first nonempty batch admits one position and subsequent batches add
one each up to the configured count. There is no background refill.

For [grid and filmstrip thumbnails](research/2026-12-30-gpui-admission.md#pausing-distant-thumbnails-under-memory-pressure),
warning and critical pressure pause new distant reads. Selection,
visible and nearby work stay eligible. Active reads finish and retained
images stay available. On recovery a paused folder resumes without
input, initially with one slot. Each completed background read restores
one more slot up to four. The final retained directory size is unchanged.

Under ordinary conditions GPUI keeps its two-position default and starts
the selected Full without waiting for a pause in navigation. A
[window comparison](research/2026-12-29-gpui-window.md#directional-predecode-with-real-zoom-input)
found that withholding JPEG predecode on zoom lost useful handoffs.
Delaying a new HEIF decode during rapid navigation reduced native starts
but also delayed focus when zooming 150 ms after stopping.

Hits move to the front. When the budget is exhausted, a new preview normally
replaces the fourth most recently used item, keeping the latest four together
while older entries survive a long forward scan. Every 32nd eviction instead
retires the oldest entry. The number of hits depends on frame sizes and order.

Each selection still goes through Core admission and a live resource lease.
GPUI compares the path, source and policy revision, projection generation,
candidate, processing history and geometry. A matching file lease is checked
again before reuse. A hit skips materializing the encoded payload and creates
a new drawable after restoring its exact BGRA pixels. Resource IDs can change on restore.
The preview cache keeps no native lease, source mapping or GPUI texture.
Clearing the cache or switching folders fences pending writes. Full delivery
retains its own native-detail and camera-crop requirements.

On a miss, uncropped RGB JPEG previews, including embedded RAW JPEGs, use
the pinned libjpeg-turbo decoder at full sampling. Resize before applying
EXIF orientation and retain the ICC conversion. On systems with at least
four logical processors, a large RGB resize may use one additional thread.
The two workers filter four [1024 px strips](research/2026-12-29-gpui-window.md#jpeg-fit-scratch-buffers)
along the 4096 px axis into disjoint parts of one RGB destination. Both
read across joins and reuse their filter buffers from the center outward.
A busy helper slot uses the serial filter. Cropped previews keep
orientation before crop. A decoder rejection falls back to the portable
decoder. Metadata and RAW rendering share a successful dimension probe only
while the same selected file mapping is alive.

For uncropped RGB JPEG Full images at native size, EXIF orientations 5–8
transpose directly from portable decoder samples in strips of up to 32
source rows. Whole-frame RGBA consumers check cancellation between strips.
ICC conversion still runs on upright pixels. Crops use upright coordinates.

For upright, uncropped RGB8 JPEGs with no color transform, GPUI retains
the decoded RGB source while building Full tiles. The same applies to
EXIF 5–8 above 4096² pixels. Each tile reads the corresponding source
rows, applies the orientation and writes directly into its own BGRA frame.
Smaller rotations retain the whole-frame conversion to preserve the
timing of the next thumbnail. A prefetched RGBA hit keeps its existing
allocation. When predecode produces RGB, GPUI expands directly into the
final CPU BGRA tiles. A hit transfers these buffers after validation.
The [prefetch comparison](research/2026-12-29-grid-work.md#moving-prepared-frames-into-the-selected-photo)
shows the reduction in peak memory. Cache admission still estimates
four bytes per pixel and charges the retained buffer capacities.
The worker checks selection and shutdown before each tile. Rotation keeps
the same tile bounds. See the
[rotated tile comparison](research/2026-12-29-grid-work.md#rotating-rgb-directly-into-native-tiles).

GPUI also builds [Full tiles from opaque RGB8 PNGs](research/2026-12-30-gpui-cancel.md#packing-the-z6-full)
when their long edge exceeds 4096 px and no orientation, geometry,
resize or ICC conversion is required. A tagged PNG or alpha channel
keeps the existing RGBA path.

For [verified local D850 and Z6 TIFFs](research/2026-12-30-gpui-neighbors.md#reading-the-selected-tiff-strip),
macOS and [Windows GPUI](research/2026-12-30-windows-browse.md) can read Full tiles
directly from the primary RGB strip. On Windows this requires a confirmed fixed
disk volume and a path free of reparse points. A
live projected Full or an existing producer takes precedence. The native
session keeps no Full PNG. Repeated visits can read the source again.
Three window pairs on APFS gave first-visit viewport times of
716.66–783.53 → 33.28–233.33 ms for the D850 at 50 ms, and
133.33–166.65 → 16.64–16.67 ms for the Z6 at 150 ms.
If centered zoom arrives after the strip starts, [prioritize unread
tiles](research/2026-12-30-gpui-neighbors.md#zoom-arriving-between-tiff-reads)
once. On a repeated D850 visit, this reduced viewport wait from
183–200 ms to 33 ms. With fresh APFS clones one Z6 replay stalled
after input feedback. The retry completed. Keep the failed run separate.

The [Z6 strip grid](research/2026-12-30-gpui-neighbors.md#centering-a-z6-strip-band)
keeps the center of a 100% view in one 1024-row band. On three pairs
with new file identities, median viewport wait at a 150 ms target fell
from 350 to 267 ms. Full merge rose from 615 to 643 ms. The six extra
edge tiles add no pixels or queue slots. D850 keeps the existing grid.

A centered 100% [TIFF upgrade](research/2026-12-30-gpui-neighbors.md#color-conversion-on-the-original-rgba-buffer)
can borrow the idle JPEG helper for the ICC conversion of an uncropped
PNG. Recheck the selection and view at conversion time. Split only at
whole pixels and keep the original RGBA layout. Each half uses a private
transform and checks cancellation at least every 256 Ki pixels. The
existing 32 Mi pixel threshold and four-way host minimum apply. A busy
helper leaves the original serial conversion in place.

On a [TIFF](research/2026-12-30-gpui-cancel.md#centering-a-tiff-upgrade)
or [RAW](research/2026-12-29-gpui-fit-input.md#centered-detail-during-a-raw-upgrade)
interim upgrade, GPUI can learn the centered 100% view while Full is
in progress. Sample the current selection once before tile delivery.
Send the focus area, the rest of the viewport, then the remaining tiles.
Fit, pan and a different selection invalidate the hint. In six pairs
both Nikon TIFFs showed the viewport sooner. Sending the whole image
took longer.

For a [centered JPEG at Full submission](research/2026-12-29-gpui-fit-input.md#centered-jpeg-at-full-submission)
at 100%, the worker delivers tiles intersecting the center first, then
the rest of the visible area, then the remainder. Each group keeps row
order. A later zoom or pan leaves an active job alone. For source pixels
the offscreen comparison reduced viewport P95 from 938 to 869 ms but
increased selection-to-Full-merge P95 from 1045 to 1100 ms.

[Prepared JPEG tiles](research/2026-12-30-gpui-tiles.md) use the same
order when the last focus tile would fall beyond two batches of six
updates, counting Begin. Earlier hits stay in row order. Transfer each
frame once by its original coordinates. For two large prepared hits,
median time to viewport coverage fell from 122 to 58 ms and from 147
to 62 ms. Full merge took 20 ms longer on the first photo. These are
offscreen callbacks on three pairs per photo. Window timings remain open.

For an upright, uncropped Full JPEG larger than 4096 on the long edge,
the exact [generated Adobe RGB profile](research/2026-12-29-native-browse.md#camera-jpegs-in-adobe-rgb)
also permits a packed RGB source when no resize is needed. Little CMS
converts in place and checks cancellation every 262,144 pixels. The
portable decoder, pixel limit and four-byte tile budget stay the same.
Other ICC profiles still follow the existing RGBA path.

When a previous draw has a centered 100% JPEG zoom still waiting for
the fitted preview, [submit Full when that preview arrives](research/2026-12-30-gpui-focus.md#requesting-full-when-fit-arrives).
Recheck the selection, zoom, visibility and pending Full state first.
A small original still completes from the preview. A prepared overlap
keeps its normal draw callback. For a large fitted original with the
generated DCF profile, the [idle color helper](research/2026-12-30-gpui-focus.md#color-conversion-with-and-without-a-full-handoff)
is available to this waiting zoom. Ordinary Fit and prefetch retain
their serial color pass. On the 60 Hz Mac, all 12 paired zooms
reduced time from Fit receipt to the Full request. Two viewport
callbacks still took one refresh longer.

The [macOS diagnostic build](research/2026-12-30-gpui-focus.md#matching-a-zoom-layer-to-metal-presentation)
pairs each zoom, pan and timed visit with its scene submitted to Metal.
On the 60 Hz Mac the first response sometimes arrived two or three refreshes
after the GPUI callback. Use the drawable's positive presentation time
for that scene. A [return pan](research/2026-12-30-gpui-focus.md#presentation-across-pans-and-timed-visits)
was presented before its callback. A fixed offset is unreliable. The
measurement ends at system presentation and excludes panel response.

Run `pnpm gpui:perf loop 3 <jpeg1> <raw1> <jpeg2> <raw2>` on a Release build.
Read `frame_proxy_ms` and `preview_reused` for each selection. The probe waits
for Full and metadata before advancing. Most JPEG and RAW Full timers begin
after the fitted frame. HEIF can start in parallel. GPUI can also request a
prefetched JPEG Full over a drawable thumbnail on the next frame, once the
current original has been read. This applies to uncropped originals with a
long edge of at least 4096 px. A matching path is only a scheduling hint.
If the neighbor is still hashing the source or [converting the nearest
JPEG](research/2026-12-29-gpui-window.md#switching-during-jpeg-tile-conversion),
the [first frame can recheck
the cache](research/2026-12-29-grid-work.md#checking-a-neighbor-at-the-first-frame)
without forcing a redraw. Only a published entry advances the request.
Both ready and finishing hints bind the fitted source identity. Full can
borrow the still-live JPEG input after validating its own lease. The
worker checks the current bytes and geometry before using those pixels.
When claiming an in-flight decode, an [independent input comparison](research/2026-12-30-gpui-browse-checks.md#leaving-during-an-input-comparison)
checks for cancellation before starting and after every matching 1 MiB
chunk, including the final partial chunk. The same immutable allocation
can skip this byte walk.
If the [thumbnail arrives after selection](research/2026-12-29-grid-work.md#a-thumbnail-arriving-after-selection),
the hint survives until a normal draw with that thumbnail. The fitted
frame can still initiate Full first. See the
[prefetch handoff measurements](research/2026-12-29-grid-work.md#prefetched-jpeg-handoff).

For uncropped JPEG Fit over 64 KiB, the portable metadata decoder can
use [only the header through the start of the first scan](research/2026-12-29-grid-work.md#jpeg-fit-metadata-input).
The native decoder, grayscale path and portable fallback still read the
complete JPEG. Full keeps the original pixel and orientation checks.

For an explicit zoom on a JPEG predecode miss, GPUI can start the usual
Full worker after the thumbnail or [standalone embedded preview](research/2026-12-29-loupe-pan.md#explicit-zoom-over-a-standalone-embedded-preview)
gets its first frame, while the fitted preview is still converting.
The callback requires a drawable base, the same selection and continued
zoom. A pending [Space cycle](research/2026-12-29-grid-work.md#space-during-jpeg-fit-in-the-window)
can schedule this check during the draw that resolves its scale. Returning
to Fit before the callback suppresses the overlap. Core compares the encoded
input size plus both drawable extents at four bytes per pixel with the
unused portion of the 256 MiB recent and neighbor budget. The fitted
short edge rounds up. With a standalone embedded base, the estimate
also includes its buffer and one native RGBA source alongside the tiles.
Decoder scratch, active tiles and textures still have independent costs.
A normal selection, a smaller image, an unverified original or insufficient
headroom keeps the previous start time.

Explicit zoom on a JPEG, [TIFF or HSP](research/2026-12-30-gpui-neighbors.md#distant-thumbnails-during-zoom)
[holds new distant thumbnail reads](research/2026-12-29-gpui-window.md#distant-thumbnails-before-the-first-jpeg-tile)
from input, [even before the first base](research/2026-12-30-gpui-neighbors.md#holding-distant-reads-before-the-first-base),
until a detail tile [enters the zoom layer](research/2026-12-29-gpui-fit-input.md#the-first-visible-jpeg-tile).
The tile must intersect the viewport and pass the crop check. A completed
load or the end of zoom also releases the hold. The visible filmstrip and
nearby requests stay eligible. A [hidden filmstrip](research/2026-12-30-gpui-hlg.md#returning-to-a-filtered-folder)
contributes no visible cells. Its absence must still allow folder reads
to resume. An earlier M1 window comparison with the
hold ending at the first merge moved four reads per session out
of that interval with no change in total thumbnail starts. The slowest
initial response increased from 473 to 498 ms. Keep initial response
separate from the 16.6 ms P95 once a base is ready.

Both requests retain their own admission and lease checks. Only a matching
selection, projection, source and geometry can share the fitted worker's
still-live compressed input. The selection holds a weak reference. When
the input is gone, Full reads its validated resource as usual. A replaced
source cannot supply new tiles over the old base. Without a drawable base,
the viewer waits for a base or complete detail before replacing the loading
indicator. See the [bounded JPEG measurements](research/2026-12-29-grid-work.md#explicit-zoom-during-jpeg-fit).

GPUI can also advance [Full on a cold RAW zoom](research/2026-12-29-gpui-window.md#zoom-during-a-cold-raw-preview).
For a folder selection that lacked a thumbnail, the fitted worker can
report a stable, uncropped camera JPEG. After drawing the thumbnail,
recheck the explicit zoom, selection, preview generation and spare
capacity. Allow for two native surfaces at the larger of the camera
and reference dimensions, the fitted pixels and three encoded buffers.
The hint carries no pixels. Full still resolves its own projection,
checks the source revision and acquires its own lease. Developed, reduced
and interim previews do not enable this overlap.

For sensor development,
`full_decode_ms` and `full_encode_ms` measure the successful backend.
`backend_total_ms` also includes preceding failed attempts and publication.

**Initial four-entry cache, Windows Release, SMB NAS, 2026-12-22**

Each version ran three isolated sessions, each with three passes over a
Sony JPEG/ARW pair and a Panasonic JPEG/RW2 pair in that order. The last
session ran the optimized build first. A separate session per version
used two passes over eight files from the same cameras. All files were
read directly from the share. The table reports median GPUI preview frame
proxy time in milliseconds, excluding the first pass of each session.

| Sequence | Revisits per build | Before | After | Reused | After under 150 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Four files, JPEG | 12 | 1121 | 70 | 12 | 11 |
| Four files, RAW | 12 | 844 | 59 | 11 | 10 |
| Four files, combined | 24 | 1055 | 63 | 23 | 21 |
| Eight files, combined | 8 | 894 | 619 | 0 | 1 |

For the four-file loop, first-pass medians were 1198 and 769 ms. The
optimized revisit p95 was 270 ms and the maximum was 431 ms. In the
reversed run all eight revisits hit, with a median of 56 ms versus 719 ms.
For the eight-file loop, first-pass medians were 855 and 990 ms. One RW2
required 9.4 s of separate Full processing on first selection in the new
build. Every run delivered Full and metadata and drained all read and UI
leases. OS and SMB caches were left intact, and concurrent builds caused
variable load. These samples measure application callbacks. Physical
presentation latency and cold network performance were not measured.

**Under cache pressure, Windows Release, SMB NAS, 2026-12-22**

The comparison starts from the four-entry build above. Two isolated runs
per version read JPEG/ARW and JPEG/RW2 pairs from the same share. The second
comparison reversed the build order. Eight files ran twice per session.
Twelve files ran for two passes in one session and three in the other.
The table pools revisits after the first pass and reports median
`frame_proxy_ms`. The eight-file set now fits. The twelve-file set still
exceeds the 256 MiB pixel budget.

| Sequence | Revisits per build | Before (ms) | After (ms) | Reused | After under 150 ms |
| --- | ---: | ---: | ---: | ---: | ---: |
| Eight files | 16 | 655 | 70 | 15 | 13 |
| Twelve files, JPEG | 18 | 894 | 106 | 10 | 10 |
| Twelve files, RAW | 18 | 375 | 63 | 14 | 14 |
| Twelve files, combined | 36 | 594 | 70 | 24 | 24 |

The twelve-file third pass retained six hits. For the 12 selections that
still missed across both runs, matching the same file and pass in the old
build gave 708 ms before and 607 ms after. The optimized twelve-file p95
was 813 ms. Two eight-file hits took 1.51 and 2.21 s, including 1.44 and
2.15 s in Core. First-pass medians were 535 to 622 ms for eight files and
683 to 653 ms for twelve. OS and SMB caches remained populated and builds
ran concurrently. All 186 selections delivered Full and metadata with at
most one shared media open per selection. Every run drained its leases.

Two RW2 files required sensor development at 4008 × 6008. Counting only
first selections in each fresh profile, including one standalone run per
version, the median Full callback after preview fell from 9666 to 4381 ms
(seven observations per build). The new median LibRaw decode took 3059 ms
and the median JPEG encode took 220 ms. ARW selections in these loops used
the camera JPEG. These timings do not measure physical display latency.

For a same-source comparison set `OXY_RAW_FIXTURE` to a RAW file and run
`cargo test --locked -p oxy-media --lib full_sensor_and_jpeg_match_the_reference_pipeline -- --ignored --nocapture`.
On one of the RW2 files, the developed raster matched the stock LibRaw
output byte for byte. Decoding the old and new quality-95 JPEGs yielded
mean absolute RGB differences of 0.65, 0.55 and 0.71 on the 0–255 scale.

The GPUI filmstrip uses Kit's horizontal virtual list. It reuses item sizes
until the item count, orientation or height (84–300 px) changes and feeds the
rendered range into the grid thumbnail queue. Scrolling the strip leaves the
active preview and full-image requests alone. Burst detection starts with
24 visible entries and continues in batches of up to 64. Discard obsolete
results after a folder or filter change. See the
[module comparison run](research/2026-12-15-gpui-parity.md).

Refactoring guardrails and regression checks: [Performance invariants](PERFORMANCE_INVARIANTS.md).

Folder migration runs one CoreRuntime worker and yields between copy/hash
chunks when foreground browsing is active. Directory opens keep their existing
non-recursive path during copying. Recopying changed files and hashing staged
bytes run before acquiring the cutover gates. A final identity scan retries
preparation outside those gates if the source changed. Cutover rebinds only
facts under the moved path, and invalidates only the affected subtrees of
surviving roots so the background reindex can reuse unrelated rows. The original
tree remains on the source volume as a backup after cutover.

Loupe full-image predecode starts only after the selected image's presentation
is ready. Settings → Media stores a maximum of 0–20 subsequent images (default
2; 0 disables it), following the current browsing direction without wrapping.
One speculative image runs at a time through the existing core full queue;
preload admission captures the current selection epoch without selecting the
neighbor. Selection changes cancel old work and reject late admission. RAW
interim results do not advance the window. HEIF reuses the tile presentation
and sharpening identity, including its retained browser drawable. Other formats
retain decoded full artifacts in the existing bounded browser cache. The count
limits work ahead. Before starting a speculative browser decode, known pixel
cost must fit alongside protected images in the 512 MiB cache. The browser
checks actual dimensions on load and available bytes again after decoding.
When a selected image alone exceeds the budget, only a stale entry for
the same URL is removed. The mounted image retains its own lease.
The filmstrip protects HEIF drawables by source revision and sharpening
setting alongside the ordinary image URLs. An HEIF neighbor can reuse a
retained node without moving it. Before requesting a neighbor, the browser
checks the upright display dimensions from a matching folder thumbnail
when available. With unknown dimensions it can only skip the request if
the protected pixels fill the budget. The native reply supplies the size
for a check before mounting a JPEG or sizing a tile canvas. Native work
can already have started. The browser checks again before retaining the
result. A foreground selection always proceeds.
After renewing a native lease, preloads recheck the registered URL before
fetching. Invalidating a speculative Full cancels its pending browser load.
A rejected decode cannot populate either image cache. Mounted images keep
their own leases. If evicting a decoded neighbor releases its last lease,
selecting it still requests Full immediately. The browser keeps the base
image visible and waits for renewal before loading the old URL. A new
descriptor or retained pixels can display immediately. Mounting a new
reader alone cannot confirm the old lease. The separate folder thumbnail
store keeps all decoded thumbnails for the active folder.

The WebView indexes Rust image projections by path and render level. Each
accepted revision publishes a new snapshot for that level. A single result
or file removal wakes only that path's subscribers and avoids copying the
directory. The filmstrip watches the selected photo and up to two
neighbors in each direction for changes to protected URLs. Other visible
thumbnails continue to load without reserving space for their Full images.
An interim RAW waiter watches its own path until Full,
failure or invalidation. Directory invalidation and cache clearing still
notify all mounted paths and advance the Loupe generation.

The general image cache keeps up to 1,024 drawables and 256 native pins.
The pin list follows the same recency order as the drawables. Passing
the pin limit releases the oldest unprotected pin first while keeping
the pixels available. Each hard limit still applies when every entry is
protected. Size snapshots held by React contain only width and height.

The WebView grid and filmstrip share outstanding visible summary requests
for the same path, modification time, size and sidecar presence. A viewport
change sends newly visible paths immediately. After the reply, later visits
can revalidate XMP through Core. Refreshing a directory reissues its visible
requests and discards late batch replies for those paths. A failed batch
can retry paths shared by another request that are still visible.
Filter, background, edit and selected detail requests remain independent.

Metadata summary and detail admission each capture the adjacent XMP once. The worker derives
markings and keywords from the same bytes used for the projection fingerprint,
and cache hits reuse the summary projection. Tag reconciliation verifies the
adjacent XMP version separately, reuses the captured bytes after validation,
and skips a source version it already observed.
After directory pages render, the frontend admits discovered sidecars in batches
of at most 32, yielding 200 ms between batches at background priority. Visible,
filter and selected requests retain their higher priorities. This pass does not
read native metadata for photos with sidecars or add work to folder enumeration.
Changed tag imports coalesce UI invalidation and refresh only affected assignment
queries and active tag-filter results.
For Sony HIF, rating, color and pick filtering reads the primary image's
embedded XMP extent directly when there is no sidecar. The digest and summary
share that packet. Supported layouts stay out of libheif's process-wide item
read lock. Admission uses one fingerprint for the queue key and observation.
The browser stops automatic filter pagination after an error and exposes retry.
The [2026-10-15 sidecar validation](research/2026-10-15-sidecar-markings-validation.md)
records exact XMP parity and local release component timings; it does not qualify
cold NAS or first-paint budgets.

Tag browsing builds one committed SQLite projection per revision on an
independent WAL reader. Selecting a tag or opening a directory reuses that
projection. Folder results carry no media requests. Directory media retains
foreground priority while a manual scan or post-paint tag warm reads metadata.
Explicit rating, color, and flag filters enrich the selected tag and directory
scope in bounded batches before counting folders and paging photos. Ordinary
tag browsing uses the committed summaries directly.
GPUI and WebView use the same folder-first tag pages. The tag home grid shows
matching folders. Opening one shows matching subfolders and direct photos.
GPUI validates the display directory on a worker and switches the preview
and metadata queues only when the current navigation accepts the page.
Folder cards occupy grid slots without requesting thumbnails or shifting
photo indices in the filmstrip. The Browse badge keeps the saved session's
visible count while Tags is active. The Tags count comes from the committed
tree's photo count, independent of the number of editable tags. Near the end
of the rendered grid, request the next page using the current query cursor.
The tree layout counts and pages only roots and branches with matching photos
in the same projection. It compacts single-child, file-free paths from directory facts
committed during scanning. Manual pause parks the existing worker at its next
checkpoint and resume keeps its traversal and progress.
The manual scan commits adjacent XMP throughout the selected scope before
starting native reads. The native pass reuses directory snapshots and skips
files with current embedded observations and cached metadata facts. It saves
normalized editable and capture metadata, focus, and dimensions for later
inspector requests. The cache shares the photo's source proof and survives
restart. Editing a sidecar does not require native metadata to be read again.
See the [tag browser release check](research/2026-12-10-tag-browser-validation.md)
for measured core timings and the remaining WebView qualification.

Explicit sidecar-to-embedded writes submit one core batch and use a bounded pool
of two reusable ExifTool sessions. Native embedded values are compared before
writing, equal files remain
untouched, keyword lists replace existing values, and metadata invalidation is
per path with bounded background refresh admission. The
[concurrency validation](research/2026-10-16-embedded-metadata-concurrency-validation.md)
compares 1/2/4 sessions on disposable SMB HIF copies: 36 changed writes took
10.001 s with one session and 8.222 s with two (17.8% less). The default preserves
cancellation and in-flight partial successes; four sessions had higher component
file latency for limited extra batch throughput. In the earlier single-session
[2026-10-16 release validation](research/2026-10-16-embedded-metadata-sync-validation.md),
nine changed HIF writes on SMB took 2.709 s versus 3.470 s for the previous
writer transport (21.9% less); nine unchanged checks took 0.131 s versus 2.690 s
of redundant rewrites. These small warm samples exclude Tauri/WebView timing and
do not promise the same speed on a loaded NAS. The
[earlier diagnosis](research/2026-10-15-embedded-metadata-write-diagnosis.md)
records highly variable SMB rewrite costs; local staging remains deferred until
source proofs, recovery and attribute preservation are implemented in files.

The [2026-10-14 core refactor qualification](research/2026-10-14-core-layout-refactor-validation.md)
compares the original and four-package Windows Release WebView builds. Both pass
12 media scenarios / 34 measured runs with real HIF and 16 distinct RAW files plus
their camera JPEGs; no measured indicator exceeds the 20% regression guardrail.
Warm RAW first-preview median is 149.5 ms, close to the unchanged 150 ms budget.
Release DirectML analysis has matching per-photo counts and no measured throughput
regression. These local samples do not qualify p95, NAS, different-camera or
cross-platform performance; OS file caches were not forcibly cleared. The report
also records incremental build costs and their tradeoffs.

人物全局历史是显式跨目录的预览使用方：`get_preview` 的可选
`crossFolder` 仅由人物历史／参考视图开启，普通目录浏览维持原有目录准入。
历史视图按页返回实例，仅可见卡片请求预览，不扫描源目录。它复用有界队列、
源版本校验、取消、generation、资源 lease 和失效流程；不会另起解码 worker。
React Query 请求身份区分历史与普通目录，避免复用另一作用域取消后的请求。
人物封面复用有界缩略图，避免为每张卡片解码完整原图。HEIF 历史大图请求适合窗口的
preview，完整 tile session 仍由 Loupe 持有；其他格式沿用现有大图显示路径。
2026-10-02 实机验收发现 60MP JPEG 的现有缩略图转换会触及 256 MiB
转换预算；人物历史明确显示失败，不把它表述为已解决的媒体性能问题。

On macOS and Windows, confirmed PQ CR3 and HLG NEF previews use the camera's HEVC
picture before LibRaw extraction. On Windows, [Canon PQ](research/2026-12-30-windows-browse.md#windows-佳能-pq-预览)
and [Nikon HLG](research/2026-12-30-windows-browse.md#尼康-z8-hlg-预览)
keep the 10-bit signal in libheif and use separate build-time color tables.
Full can decode a separate CR3 grid
one tile at a time under the full RAW permit. Its cache identity and work
lane are independent of the quick preview.
Otherwise RAW preview selects the largest usable embedded camera JPEG, even below
4096 pixels. A 160×120 Nikon icon whose aspect conflicts with a proven active
area falls back to RAW development. A bounded LibRaw fallback that would
miss its target at half resolution shares the full sensor decode permit.
The [single RAW permit](research/2026-12-29-loupe-pan.md#two-raw-files-waiting-for-one-sensor-slot)
wakes waiters on release. Queued Loupe requests go ahead of waiting
prefetch and background pixel analysis. An active decode runs to its
next cancellation point or completion.
For [Full RAW development](research/2026-12-29-native-browse.md#staging-before-the-raw-sensor-permit),
each backend reserves its temporary JPEG before joining that queue.
The permit covers native development and encoding. Validation and
publication use the file lease after releasing the permit. A fallback
backend re-enters the queue with the same request priority.
The [seven-brand window check](../tests/cameras/README.md) measures consecutive
selections and records stalled frame state even without another display callback.
When a usable camera JPEG exists, Full can publish it before required
development and keep its pixels visible until the final image decodes.
The [camera integration measurements](research/2026-12-24-camera-integration.md#原机-tiff-与分页预算)
separate first and repeat metadata, thumbnail and preview times. Use
`check.py --scope regression --full --enforce-budgets` for an isolated run.
Use `check.py --scope heif --full --enforce-budgets` for the complete
HIF and HEIF group with the same first and repeat preview limits.
The active-frame sweep additionally checks full delivery at the exact
camera crop, including RW2 files with a native second JPEG.
The 256 MiB thumbnail conversion pool reserves space for the JPEG source,
the metadata decoder's copy, scaled pixels, scratch and multi-scan coefficients.
The copy ends after the first start-of-scan segment. If the probe cannot
bound that segment, the decoder and its reservation use the entire input.
Original JPEG dimension and orientation reads also use the scan header
for inputs over 64 KiB when the segment boundary is available.
The pixel decoder always receives the original byte range. If a conservative
reservation would use over half the pool, inspect at most 1 MiB of header data.
A verified single-scan stream needs no whole-image coefficient array. For
other inputs keep the conservative reservation when it fits. Beyond the pool
limit, multi-scan decoding still requires a proven bound for padded blocks
and row tables. The native decoder checks the bound again before decompression.
JPEG thumbnail diagnostics report conversion queue time across trials,
excluding header inspection and publication.

For Nikon JPEG thumbnails, a camera-written XMP packet can qualify only
when the model, firmware and capture timestamp match EXIF and no other
properties or edit markers are present. Verify the three MP index entries,
their links, image boundaries and padding. Only the matching 1620 × 1080
child with dimension-only EXIF can inherit the primary orientation and
explicit sRGB. Its first scan starts just beyond 64 KiB. Allow 68 KiB
for this header within the existing 1 MiB probe budget. Keep the standard
aspect check. Other layouts use the ordinary selection rules. Existing
primary-derived thumbnails remain valid. This does not change Full.

GPUI keeps the grid's four request slots. While a selected JPEG lacks a
drawable base or zoom detail is pending, the filmstrip refills one request
at a time. Existing reads may finish and the selected photo may still take
the next free slot. See the [paired measurements](research/2026-12-29-grid-work.md#jpeg-conversion-waits).
Large-image region reads still require single-scan JPEGs.
See [CR3/RW2 focus and preview validation](research/raw-focus-preview-2026-09-13.md).

The [2026-09-12 JPEG/RAW thumbnail qualification](research/jpeg-thumbnail-scroll-2026-09-12.md)
records bounded native thumbnails, real NAS scrolling, process memory, full-image correctness,
and local cold/warm previews. Scroll long tasks were eliminated in the measured runs.
The existing 100k-file first-page target remains unmet (570 ms versus the original build's
555 ms), and startup/GPU frame gaps plus a Sony warm-start tail sample remain visible in the report.

## Camera service budgets

Use [the pinned camera suite](../tests/cameras/README.md) with the release quality
probe on local SSD. The reference machine is an Apple M1 with 16 GiB of RAM.
These are regression targets for the fixed mix of photos. Record a baseline
again for another machine, storage class or significantly different mix.

| Service | First P95 (ms) | Repeat P95 (ms) |
| --- | ---: | ---: |
| Metadata | 8 | 1 |
| Thumbnail | 180 | 4 |
| Stable drawable preview | 450 | 10 |
| Metadata on ARW, NEF, RAF and RW2 | 6 | — |
| Thumbnail on those four RAW formats | 65 | — |
| Stable preview on those four RAW formats | 300 | — |
| JPEG metadata / thumbnail / stable preview | 12 / 250 / 500 | 1 / 4 / 10 |
| HIF and HEIF metadata / thumbnail / stable preview | 6 / 200 / 600 | 1 / 4 / 10 |
| Full, single surface | 1,500 | — |
| First page including source preparation | 4,500 | — |
| Subsequent region decode and tile preparation | 500 | — |
| Exhaustive paged scan per image | 7,000 | — |

The previous 1,029-image run measured first P95s of 10.82, 153.47 and
363.04 ms. After bounded JPEG dimension probing and faster entropy scanning,
first metadata fell from 11.00 to 5.74 ms on the same 1,032 files. Use an
8 ms regression threshold, roughly 40% above the new P95. The provisional
15 ms threshold accepted both versions. Validate on more independent runs
before using it as a release blocker. Other targets leave time for
scheduling and painting inside the 800 ms selection guard. For the four
common RAW extensions the same measurements were 4.59, 54.20 and 245.03 ms.
Check them separately so slow paths in the wider mix cannot mask a regression.
Repeat calls include cache misses. Their previous P95s were 0.051, 1.75 and
5.18 ms. Full was measured once. The prior single-surface P95 was 1,207 ms.
For 45 large photos the first page took 4,326 ms at P95. The scan target
aims to cut the previous 8,655 ms P95 by about a fifth. Track region work
independently of source development and actual interactive panning.

Check JPEG and HEIF separately as well. The 47 HEIF inputs account for
less than 5% of the run. Even a slowdown across that entire group could
escape a mixed P95 check. The 263 JPEGs measured 9.29, 222.01 and
419.75 ms at P95 and HEIF measured 3.93, 157.41 and 485.69 ms. Allow
roughly 13–30% for run variation on image work and 2–3 ms for metadata.
Retain the mixed thresholds. The extra groups only add first-call gates
in a mixed run. On a dedicated `--scope jpeg` or `--scope heif` run, check
the same repeat targets within that group. Neither dedicated run qualifies
full-resolution timing.

Run `tests/cameras/latency.py REPORT --enforce` on a complete pinned
`check.py --scope all --full` report from one build. Choose the matching
scope for a subset. Nearest-rank P95 gives one vote per file at each stage,
except that each subsequent region contributes once. Keep the slowest case,
P99 and over-limit counts. Groups below 20 observations are descriptive.
Use multiple independent runs to confirm a regression. OS file caches may
be warm. Color failures still contribute timings and fail correctness
independently. The separate 800/150 ms per-preview checks remain in force.
A first-frame callback in the window test can include a temporary HEIF
surface. In that case the native surface must also arrive within 800 ms.

[Consecutive inspector reads](../tests/cameras/README.md#inspector-and-offline-report)
use batches of 128 with two reads per photo. Report their P95s separately
from the isolated process timings. LibRaw full-resolution fallback now
uses quality 98 to preserve low-contrast detail after sRGB conversion.
Its larger cache entries do not change thumbnail or preview quality.

In the [1,040-file run](research/2026-12-24-camera-integration.md#两轮全量复测),
caching one Little CMS transform per worker for the generated DCF Adobe RGB
profile reduced repeat thumbnail P95 from 4.37 to 2.64 ms. First P95s for
metadata, thumbnails and stable previews were 5.49, 163.26 and 386.07 ms.
The HEIF preview subset measured 618.76 ms, then 465.48 and 494.07 ms in
two dedicated runs. Keep the 600 ms target and log the mixed-run miss.

A [separate Nikon Adobe RGB check](research/2026-12-30-gpui-warm.md#reusing-a-nikon-adobe-rgb-transform)
used six D850 sessions per build. The repeat thumbnail median fell
from 5.47 to 3.59 ms. First preview medians were 48.64 and 49.21 ms.
A later four-file run had a D850 repeat of 4.93 ms. Keep the mixed
camera target and evaluate the full distribution separately.

The 19-selection window run peaked at 2,117 and 2,316 MiB RSS in opposite
orders. Use `window.py --rss-mib 2560` for that scenario, about 10% above
the larger observation and 16% of host RAM. This whole-process high-water
mark includes retained surfaces and renderer allocations. The shared
256 MiB transient conversion pool still limits concurrent conversions.
For [large TIFF Full conversions](research/2026-12-30-gpui-cancel.md#staging-a-large-tiff),
acquire the staging lease first and release the conversion permit before
publishing the finished PNG. Keep the mapping and encoder within the permit.
Keep separate measurements for isolated decodes, process RSS and GPU use.
On [D850 and Z6](research/2026-12-30-gpui-neighbors.md#preserving-the-camera-jpeg)
the verified camera JPEG reduced the 1620 px preview file by 75% and
76% respectively. Track base readiness separately from zoom response and
viewport completion. The short window runs still had slow samples.
See the [camera run](research/2026-12-24-camera-integration.md#原机-tiff-与分页预算)
for results, outliers and reference limits.

## Background person analysis

Explicit person analysis uses one separate 512 MiB admission slot for temporary
media input preparation. JPEG uses scaled IDCT; RAW prefers a qualified camera
JPEG; HEIF shares loupe backend ordering and requirement-based frame selection;
PNG/WebP/TIFF decode under the same admission budget. RAW/HEIF/TIFF can reuse valid
display artifacts with their leases, without producing a second analysis cache.
Estimates include decoder working space, compressed input, scaled buffers and
scratch (including worst-case JPEG progressive coefficients); oversized inputs
fail with an explicit budget error. The existing thumbnail conversion pool stays
at 256 MiB. Analysis uses concurrent preparation, inference and persistence
stages, with one worker per stage and capacity-one channels. A single frame is
shared by detection and encoding, and released before result publication can
block. At most three transported RGB frames (active preparation, queued input,
active inference), each bounded to long edge 1600, add at most about 23 MiB.
Model sessions and native allocations are additional; this is not a total
process-memory limit. No preview queue workers run inference. Windows uses
standalone ORT DirectML device 0, sequential session execution and two host
threads per session. The [Release pipeline measurement](research/2026-09-29-ort-directml-pipeline.md)
compares real JPEG decoding, GPU inference and SQLite commits; it does not
qualify foreground responsiveness during analysis. See
[People workflow](PERSON_WORKFLOW.md) for format and delivery limits.

Before claiming the next detector task, the preparation worker
[waits for foreground reads](research/2026-12-29-grid-work.md#foreground-admission-for-person-analysis)
for up to one 300 ms quiet period. Continuing pressure still allows progress.
Cancellation and shutdown stop admission. Inference, result commits and
mirror work do not wait on this gate. With `OXY_ANALYSIS_TIMING=1`,
`prepare_admission` reports the wait separately from `prepare_claim`.

JPEG pixel preparation above the 512-edge thumbnail tier uses single-threaded
SIMD triangle convolution with RGB16 intermediates and eight fractional bits. Fractional samples are retained
until the final RGB8 conversion; integer intermediate rounding failed the
real-face embedding parity gate and is not used. Admission reserves the larger
of coefficient decoding and three RGB16 resampling buffers, with encoded input
and scratch; the one-slot 512 MiB limit remains unchanged. Thumbnail encoding
retains its prior resampler. Stage timings are opt-in via `OXY_ANALYSIS_TIMING=1`.
See [input bottleneck attribution and optimization](research/2026-09-29-analysis-input-optimization.md)
for the same-fixture performance and numeric parity results.
The [Windows three-image smoke test](research/2026-09-28-person-download-folder-ui.md)
records the original budget failure and subsequent 60 MP JPEG success; it does
not replace the large-folder or cross-platform performance gates.
The [format input measurements](research/2026-09-28-analysis-media-input.md)
separate native preparation from model inference and qualify real RAW/HIF inputs.
The shared HEIF selector prepares the measured Sony 1600-edge RGB frame in
703–761 ms without a display artifact (previous libheif path: 2693–2781 ms),
and 307 ms from a qualified display artifact in the latest serial run.
Format preparation and qualification are shared, while direct encoded display and
progressive tiles retain their existing delivery paths. Compatible display producers
can hand off a leased resource to pixel consumers with at most 50 ms waiting,
without reserving a decoder slot or waiting for persistence; this is bounded
opportunistic reuse, not a global merge of UI and background work.
These are local Release input timings, not NAS or model-inference guarantees.

## Loupe zoom rendering

Loupe computes its render box from the displayed image aspect and requested pixel
zoom. Its image uses `object-fit: fill` inside that already-fitted box: applying
`contain` again causes visible large-image distortion in macOS WKWebView even
when DOM width and height remain correct. Grid and navigator fitting keep their
existing behavior. Verification must include real Release pixels, not only DOM
geometry; see [the zoom probe](PERF_E2E.md#loupe-大图缩放回归) and
[macOS CR3 verification](research/loupe-zoom-webkit-2026-09-13.md).

RAW loupe and navigator frames follow the visible image aspect throughout
loading. Metadata provides the pixel zoom scale while a thumbnail or interim
JPEG is visible. Once the final image is displayed, its oriented dimensions
define 100% zoom. This keeps sensor padding outside the rendered frame on
cameras such as the Sony ILCE-7M5.

An explicit WebView pixel percentage survives the first layout and later
changes in display dimensions. Pan offsets scale with the rendered frame.
A [wheel gesture after an explicit percentage](research/2026-12-29-loupe-pan.md#wheel-input-after-an-early-pixel-target)
updates the available base immediately. Before Full, keep the requested
scale and gesture offset through metadata and crop changes. Fit or a
different selection clears pending input.
In GPUI an absolute percentage or zoom step preserves the panned center
within the image bounds. Neither host waits for a new IPC response to
apply the zoom to an available frame.

For oversized JPEGs, GPUI keeps a bounded page of native tiles. When the
selected preview reads an eligible original, native tiles share those
compressed bytes. With a thumbnail on screen, zoom can start decoding the
page while the fitted preview is still converting. Without a thumbnail,
a validated 640 × 480 camera JPEG in the FlashPix extension of some
102 MP Fujifilm GFX originals can supply a temporary base. Only the
regular fitted frame counts toward the preview budget. Native detail
still comes from the original. A compressed source
alone cannot resolve a pending zoom. A warm preview without the source
still uses the regular Full request. A pan
that needs exactly the same missing tiles reuses the pending decode.
Returning to Fit releases the page. For validated, restart-aligned 4:2:2
JPEG strips, the decoder limits the inverse transform and color conversion
to the requested columns with one extra chroma sample on each side where
available. These samples preserve edge interpolation and are excluded
from the displayed tile. For narrow views the decoder can also skip
entropy outside the required restart intervals. The optional index is
capped at 1 MiB and temporary compressed data at 8 MiB. Wide views retain
the full strip path.

The [restart scan](research/2026-12-29-loupe-pan.md#seeking-jpeg-restart-markers)
searches each 256 KiB chunk for marker prefixes. Fit and the first native
page can start concurrently. At the next chunk either can reuse an index
or a fallback already published by the other. Cancellation leaves an
unfinished index available for retry.

For a [paged JPEG without a color transform](research/2026-12-29-loupe-pan.md#rgb-pages-for-oversized-jpegs),
GPUI builds the missing BGRA tiles from the decoded RGB window. EXIF 5–8
transpose only the requested tiles. The 4096² threshold for ordinary
Full images does not apply to these bounded windows. A 4096² page holds
48 MiB of source samples during tile preparation, down from 64 MiB.
Images requiring a profile still use upright RGBA before conversion.

For uncropped RGB8 originals above the 256 MiB decode limit, GPUI can
reuse the single resize helper for half-size IDCT at an independent
restart boundary. Both decoders write disjoint rows of one output buffer.
If the helper is busy or the index is unavailable, decoding continues
on the current worker. The stable fitted preview uses the same filter,
orientation and color transform in either case.

## Whole-directory browser thumbnails

After the first ordinary browse page commits, the frontend continues fetching
the current directory in 250-item pages without waiting for scrolling. Each
background fetch yields an animation frame and 200 ms so painting and thumbnail
scheduling can run between pages. Thumbnail and sidecar warming keep separate
cursors into the immutable query pages. Appending a page resumes each cursor.
Replacing a scanned page invalidates the corresponding prefix.
`BackgroundPreviewPreloader` submits real
thumbnail requests for all listed assets, then filtered-out same-directory
assets. It starts after a 150 ms initial yield and keeps one background request
in flight. Visible/nearby requests retain their higher priorities; the scheduling
scope alone still only adjusts admitted work. This does not recursively enumerate
subdirectories. Search and filters do not evict retained same-directory thumbnails.

A nearby offscreen card can start the current folder's Blob transfer
directly from a native thumbnail. Its lease follows the transfer across
unmount. This avoids a second protocol read for a hidden image on the
same card. A visible or selected card can still show the native image
while that transfer is pending. After a failed copy, an offscreen card
[waits for any pending refresh](research/2026-12-29-grid-work.md#retrying-an-offscreen-thumbnail-during-replacement)
before retrying the same URL directly. A [recently released URL](research/2026-12-29-grid-work.md#confirming-a-thumbnail-after-release)
without cached pixels waits for the existing lease renewal on a small
same-folder card. The request for a fresh registration starts immediately.
See [the protocol read counts](research/2026-12-29-grid-work.md#offscreen-thumbnail-transfers).

Small encoded thumbnails are fetched into a browser-owned Blob and decoded once.
At up to 512 pixels on the longest edge, that Blob URL and decoded image are
retained directly; no Canvas/PNG round trip is needed. Larger images are reduced
by native media before delivery (bounded JPEG or alpha-preserving PNG), with
scaled content geometry and their original display geometry. Blob URLs and decoded `Image` references belong to the whole current
folder; they are not evicted by the generic 1,024-entry/512 MiB image LRU. Native
resource leases are released once the independent browser copy is ready. The
virtualized DOM still mounts only viewport/overscan images. Cached remounts use
the Blob copy without issuing another native preview request or renewing an old
descriptor. Loupe can reuse this base while loading full detail separately.

Folder changes and explicit image-cache invalidation release the copies and
revoke Blob URLs. Source revision changes invalidate the affected thumbnail;
folder generation and per-path ownership reject asynchronous copies finishing
after invalidation, including a discard followed by undo at the same revision.
Filmstrip thumbnail work tracks path, modification time and file size.
Deleting one asset removes it optimistically from every cached listing and
invalidates only that asset's metadata, image projections, decoded thumbnail,
and in-flight thumbnail request. The authoritative directory snapshot and index
still refresh in the background, but deletion does not clear or restart media
work for the remaining folder. An explicit directory refresh retains its full
directory invalidation semantics.
Memory use grows with directory size: decoded 120x160 thumbnails use about
75 KiB each before Blob/browser overhead; 512x384 copies use about 768 KiB each.
Full-size/loupe resources keep their existing bounded cache. JPEG thumbnail
planning prefers a suitable associated MPF image and otherwise reduces the
primary, with a separate native thumbnail policy. PNG/WebP also use a native
thumbnail artifact. The browser rejects oversized thumbnail delivery instead of
performing synchronous Canvas conversion. Preload delivery concurrency is capped
at four; native small-image conversion has two weighted permits and a shared
256 MiB temporary estimate, independent of existing full decoder/registry limits.
JPEG full keeps the original image, materialized off the native UI callback and
decoded asynchronously before becoming visible.

Background pagination stops at the last page or a query error and clears pending
timers when the directory/query changes or the view unmounts. Concurrent scroll
requests share the active page fetch (`cancelRefetch: false`). Metadata-filtered
browsing keeps its existing progressive pagination. This reduces waiting only
for thumbnails already warmed; it does not guarantee immediate readiness after
a distant jump. The first-page and scrolling budgets above still apply.

## Cache maintenance and queue responsiveness

Opening a disk cache never scans other sources for staging cleanup. Startup and
publication completion schedule a single coalescing maintenance worker, with at
least five seconds between passes. Cache hits do not schedule a pass. Foreground
activity can defer opening the cache by up to five more seconds. Once eviction
starts, the worker can wait up to 300 ms before each subsequent batch of 32
candidates. [These waits](research/2026-12-29-grid-work.md#yielding-between-eviction-batches)
hold no cache locks. Explicit cleanup bypasses both waits. Usage and
candidate enumeration hold a shared cross-process cache lock. Eviction holds the
exclusive lock only while rechecking one candidate's generation, file metadata
and current leases, deleting it and repairing its source manifest. Old unleased
staging files are collected by maintenance, including when below capacity.
Usage remains a periodic directory scan, so very large caches still incur O(N)
background I/O; the implementation does not claim an incremental size ledger.

Image admission is serialized per canonical path/level. Filesystem validation,
SQLite transactions and event emission run outside the global queue mutex.
Before admission/reply, selection, cancellation, directory and invalidation
generation are checked again. Projection writes also release the map lock during
SQLite work; optimistic descriptor restoration rejects an older state revision.
Native queue snapshots execute on a blocking worker and use `try_lock` for every
queue and active request. Busy queues retain their last sample and are listed in
`staleQueues`; an unseen busy queue is omitted rather than reported empty. The
dashboard permits only one snapshot request at a time. Native worker-wait and
collection timings are reported separately from the observed IPC round trip.

HIF preview candidates use one manifest read for the ordered display/embedded
policies, plus a mandatory recheck after the producer lock. The unused manifest
LRU was removed: filesystem timestamps were never a valid coherence token and
all production reads already bypassed it. Source, lease and generation checks
remain in place, as do normal asynchronous disk persistence and decode fallback.

## Historical verification log

The entries below are dated implementation and benchmark evidence. They are not
the current requirements: use the budgets above together with
[`PERFORMANCE_INVARIANTS.md`](PERFORMANCE_INVARIANTS.md) for that. New detailed
investigations belong in [`research/`](research/); keep only a short result and
link in this document.

- 2026-09-12: Cache maintenance, preview admission, HIF candidate lookup and
  small browser Blob retention were optimized. Final Release/WebView2 warming
  completed all 1,100 HIF paths in 29.30 s, versus the earlier 150 s experiment
  retaining only 678. Late native thumbnail total median was 8 ms; four warm
  jumps issued no native preview requests. Snapshot collection now uses
  nonblocking locks and stale samples: 115 samples had 18 us median / 34 us max
  native collection time, including two busy metadata samples. Whole IPC RTT
  was 0.8 ms median / 4 ms P95 / 87.4 ms max. First-page paint was 361.7 ms,
  above the 300 ms target; this remaining render delay is not claimed fixed.
  Frontend 200 tests/type checks/build, Rust workspace tests plus affected-crate
  follow-ups, workspace Clippy/fmt, desktop build and HIF filmstrip checks passed.
  [Implementation, measurements and limits](research/hif-thumbnail-optimization-2026-09-12.md).

- 2026-09-12 (before cache/queue optimization): Whole-directory browser thumbnail retention passed the new
  `folder-thumbnail-retention-png` release/WebView2 scenario with 1,100 real
  160x120 PNG files. First page painted in 81.1 ms; background warming took
  20.53 s. Four warm grid jumps painted all visible Blob images in 58.7/68.0/
  86.0/79.5 ms with zero additional native preview requests. The probe includes
  a minimum 40 ms settling wait; these are readiness checks, not precise paint
  timestamps. Retained raster size was 84,480,000 bytes (excluding Blob/browser
  overhead). Native registry peaked at 51/512 entries and ended with no UI or
  read leases. [Native marks](research/folder-thumbnail-retention-2026-09-12.json).
  An isolated Chromium probe with simulated native transport also retained
  1,100 thumbnails beyond generic LRU pressure, painted first/last groups with
  no native calls, resized a 4000x3000 original to 512x384, preserved crop
  geometry, and released the previous directory's Blob URLs and image refs.
  That browser prototype has since been removed; the retained-thumbnail budget is
  enforced by the `folder-thumbnail-retention-png` and `-hif` scenarios above.
  Resize-to-512x384, crop geometry, and Blob URL release on directory change are
  **not** covered by the harness.
  Release HIF filmstrip scrolling passed (three readiness checks at 25.7–26.5 ms).
  Type checks, 198 frontend tests, frontend build and desktop build passed.
  The 1,100-HIF cold warming experiment did **not** complete within 150 seconds:
  678 copies were retained and the next request was still progressing. Native
  thumbnail preparation grew from tens to hundreds of milliseconds as the
  artifact directory filled. At that point `DiskMediaCache::new` repeatedly called
  `cleanup_staging`, which traverses source directories; this is a code-grounded
  candidate for the growing maintenance cost, not a measured attribution of all
  elapsed time. No Rust cache behavior was changed in that initial step. Browser
  retention success must not be presented as a fix for cold HIF preparation.

- 2026-09-11: Filmstrip thumbnail consumers now share in-flight IPC requests;
  pending work follows current viewport/overscan scopes, and at most two
  worker-active thumbnails may finish after their last consumer leaves the
  same directory. Three alternating release/WebView2 A/B pairs over 241 local
  HIF files measured median stop-to-whole-viewport readiness **741 -> 634 ms**
  (14% less waiting). One pair was 3.4% slower; this is a small local sample.
  Each after sweep requested all 199 encountered files once, compared with
  371–374 requests before; median cancellation messages fell **359 -> 152**.
  Warm filmstrip return stayed about 26 ms. Caches and app state were isolated;
  OS file cache was not cleared. Frontend checks/184 tests/build and Rust
  formatting/workspace Clippy/workspace tests passed. Packaged cold HIF,
  cached navigation, filmstrip, and JPEG/HIF resource checks passed.
  The JPEG registry peaked at 283 of 512 entries and settled to 78 for 78
  displayed images; rapid selection across 80 HIF paths peaked at 80 entries
  and settled to 32. [Implementation and limits](research/filmstrip-scheduling-2026-09-11.md),
  [A/B samples](research/filmstrip-scheduling-measurements-2026-09-11.json).

- 2026-09-11: Windows FFmpeg now publishes each completed JPEG tile while the
  decoder process is still running, using atomic image2 output files. The
  selected-image path also skips the two generic executable capability probes;
  per-file grid validation and decode fallback remain. Three release/WebView2
  cold runs per version on the same local `DSC03306.HIF` folder measured median
  first full tile **1033 -> 747 ms** and all full tiles **1082 -> 843 ms**.
  Session preparation fell **245 -> 126 ms**; embedded-preview load remained
  **106 -> 110 ms**. All three new samples confirmed computed Canvas visibility
  `visible` with only 1-2 of 6 tiles drawn, before backend completion. Every
  sample finished all 6 tiles without failures or fallback. Each sample used a
  new process and isolated app data/artifact cache; OS file cache was not cleared.
  These are sequential three-run batches, not the broader P2 alternating A/B or
  NAS matrix. [Phase timings](research/hif-benchmark-data/streaming-jpeg-webview.json).
  Release smoke scenarios also passed full-artifact warm reuse, navigation-cache
  returns, and rapid selection across 80 HIF paths. The warm sample loaded its
  preview in 88 ms and full artifact in 158 ms; the 150 ms budget applies to the
  first preview. Frontend checks/178 tests/build and Rust fmt/workspace
  Clippy/workspace tests passed. Partial decoder failure hides the incomplete
  canvas and rejects pending tiles; no incomplete session is cached.

- 2026-09-10: Sony HIF fast JPEGs now carry display-oriented content geometry
  in their artifact presentation. The original 160px JPEG is retained; CSS
  removes verified padding and maps the content to the full image's logical
  canvas without re-encoding or waiting for metadata/full decoding. The bounded
  256 KiB fast read / 2 MiB fallback remains. Three final release/WebView runs
  measured cold HIF first-preview at 37–46 ms (median 38 ms, 800 ms budget),
  first tile at 337–341 ms, warm first-preview at 36–39 ms (median 38 ms,
  150 ms budget), and warm full artifact at 46–49 ms. Both scenarios passed;
  no matching baseline exists, so this establishes budget compliance, not a
  before/after speedup. The browser regression with the real oriented JPEG
  verified unchanged canvas/focus bounds when metadata arrives and the full
  representation replaces the thumbnail. These are local fixture results,
  not a broader Sony camera or NAS benchmark.

- 2026-09-10: Directory-tree foreground reads now run independently of older
  requests and the browse background gate; collapsed descendants are discovered
  by a separate background queue. One rebuilt release/WebView
  `folder-open-100k` run measured first-page paint at 474 ms (300 ms budget:
  failed), with directory enumeration at 368 ms. There is no recorded baseline
  for this scenario, so this run does not establish whether the change caused
  a regression. NAS rapid-switch latency and large nested-tree memory usage
  have not been measured.

- 2026-09-10: Removed the scroll-idle resource gate for grid/list/filmstrip and
  expanded overscan to 6 rows / 16 items / 12 items respectively. Preview workers
  and the shared decode gate use available logical CPU count (8 on this Mac),
  with a selected-image reserve on multicore systems. UI decoded images and HEIF
  completed presentation nodes share a 1024-entry / 512 MiB LRU; cached-only
  native pins are capped at 256 so tiny thumbnails cannot exhaust the native
  registry's 512 slots. Immutable resource status updates retain decoded pixels.
  Real HIF return testing found and fixed both a 180–220 ms full-canvas copy and
  a parent effect that overwrote a cache hit with the loading state. Returns now
  reattach the retained presentation node and reset selection state before commit.
  Three isolated release/WebView runs of `navigation-cache-jpeg` verified 12
  cached returns at 4–9 ms (median 5.5 ms). `navigation-cache-hif` verified 24
  returns across sharpened canvas and unsharpened artifact presentations at
  6–75 ms (median 8 ms), with an explicit memory-cache-hit requirement.
  Earlier cold/warm JPEG first-preview median/P95 was 53/66 and 60/61 ms;
  cold HIF was 40/49 ms, with first tile at 374/507 ms.
  Three continuous grid-scroll runs over 600 JPEGs completed every stopped
  viewport in 27–59 ms. The small-grid pressure test painted all 600 images,
  peaked at 277 native entries, and settled at 61 entries for 61 mounted images;
  the 80-HIF rapid-selection test revisited the last eight full images and
  settled at 28 entries for 28 mounted images. Both passed cache-maintenance
  protocol-read checks. These are local fixture results, not NAS measurements.
  Final unlocked release verification passed three `filmstrip-scroll-hif` runs:
  all 36 moving samples had all 17 visible thumbnails painted, with each sweep
  taking 644–710 ms and whole-viewport readiness confirmed 27–33 ms after stop.
  Three final 600-JPEG grid runs had 33/36 moving samples fully painted (the
  minimum was 31/32), with all stopped viewports ready in 27–30 ms. Grid sweeps
  took 1.62–2.72 seconds; these samples establish continued loading during
  scrolling, not a frame-rate guarantee. The 100k first-page budget is not
  claimed here.

- 2026-09-09: On the reported 383-entry SMB HIF folder, three release/WebView continuous-scroll
  runs per implementation measured stop-to-whole-viewport readiness. Median times at the three
  stops changed from 1067/889/820 ms to 397/391/394 ms. The fixes bound the normal Sony prefix read
  to 256 KiB (2 MiB fallback), remove generation-read contention with background publication, and
  avoid unchanged manifest rewrites during prune. Worker count and the 160 ms scroll-idle gate
  are unchanged. App artifact caches were isolated/cold; OS/NAS caches were not cleared.
  Reproduce with `--folder <path> --grid-scroll --cold-cache --runs 3`;
  [case details and validation limits](research/nas-hif-grid-latency-2026-09-09.md).

- 2026-09-08: Final media-cache review fixes were measured with a rebuilt macOS release binary,
  three isolated packaged-WebView runs per route, and repository fixtures. Median/P95 first-preview
  times were JPEG cold 86/89 ms and warm 70/72 ms; HIF cold 59/69 ms; ARW cold 61/69 ms and warm
  44/51 ms. The explicitly named sharpened `warm-loupe-hif-tiles` route rejected non-cache backends;
  after a successful warmup and managed-artifact check, all three runs used `cachedArtifact`: first
  preview 45/53 ms, first tile 244/252 ms, and all tiles 564/572 ms. The 150 ms warm preview gate passes,
  but tile completion has no 150 ms claim. Warmup failures/missing marks now invalidate measurements.
  The 100k scenario was corrected to clear isolated data before every sample: first-page paint was
  753/759/763 ms (median 759, P95 763), comprising 645/646/659 ms to first-page IPC return plus
  104/108/113 ms from return to paint. A later instrumented run, after batching scanner progress,
  deferring rebuildable snapshot serialization/persistence behind bounded coalesced epoch/revision
  fencing, and caching name sort keys, measured 519/498/465 ms (median 498, P95 519). Its median/P95
  split was 84/110 ms enumeration, 330/341 ms accurate size/mtime attributes, 0/0 ms response-path
  snapshot serialization, 0/0 ms snapshot persistence/enqueue, 10/11 ms sorting, 435/452 ms native,
  437/454 ms IPC, and 57/79 ms return-to-double-rAF paint. The gate remains failed without weakening
  the 300 ms paint metric or the complete-summary contract. The intermediate synchronous-persistence
  measurement is documented in `archive/plans/media-cache-redesign.md`; it is paired implementation evidence,
  not a historical baseline claim. Windows/Linux lock, rename/sharing and packaged protocol behavior remain
  unverified environment gates.

- 2026-09-08: Media-cache v2 application acceptance used a freshly built macOS release binary and
  runner-owned app data/cache under `tests/perf/.reports/.runtime/`; no normal user database/cache was
  read or cleared. Final single packaged-WebView samples measured cold/warm JPEG at 61/57 ms, cold HIF
  at 62 ms to first preview (461 ms first full tile), and cold/warm `DSC00529.ARW` at 62/39 ms. A warm
  HIF run reached first preview in 38 ms and first/all tiles in 336/491 ms, but timed out waiting for the
  scenario's `image:loaded@full` mark, so its 150 ms full-artifact gate is not passed. The 100k
  synthetic-directory first-page sample was 1039 ms and remains above the 300 ms budget. These
  are one-run functional samples, not a new baseline or P95. Windows/Linux protocol/CSP and cache
  lock/rename/sharing matrices remain unverified. The custom-protocol materialization budget covers
  Rust's concurrent `Vec<u8>` construction only; Tauri owns the response body after return and exposes
  no response-drop accounting hook.

> `tests/fixtures/DSC00449.HIF` 等真实照片 fixture 不再纳入 git 历史；获取方式与校验和见
> `tests/fixtures/README.md`，缺失时相关测试会自动跳过，可用 `OXY_HIF_FIXTURE` 指定路径。

- 2026-09-05: Phase D 的 macOS release 后测使用 `tests/fixtures/DSC00449.HIF`、隔离临时冷缓存和
  `heif_display_bench ... 5 scroll`。经表示事实识别的 Sony 160px JPEG 五次后端总耗时为
  16/5/3/11/5 ms，端到端函数样本 median 7.90 ms、min 6.80 ms；每次产物为 120×160、约 8.1 KiB。
  这是 D 后单平台样本，不是与 D 前相同构建的成对比较，也不含 Tauri/WebView paint，不能据此
  宣称跨平台或完整交互无回归。generic HEIF 512/4096 和 RAW/color fixture 矩阵仍需补测。

- 2026-09-05: Directory browsing persists independent complete snapshots and
  reuses them across process restarts without a completed root index or a
  filesystem stat. Successful background validation atomically replaces the
  saved list; failure retains it. Explicit invalidation fences late results
  and writes a tombstone so an obsolete index cannot reseed it. Pagination
  pins a revision; the previous immutable list survives background replacement.
  Foreground list/visible-preview work pauses index and snapshot scans at entry
  boundaries and directory-tree work at job boundaries. Only one nearby/preload
  decode starts at a time. Running OS I/O and decodes remain non-preemptive.
  One-pass file/XMP pairing and Windows DirEntry attributes avoid per-photo
  sidecar probes and path stats. Paging sorts references and clones only its
  returned summaries. Size/mtime remain accurate; temporary filesystem-order
  pages are not published.

  Read-only debug backend measurement on a registered NAS directory with 2,164
  photos, using isolated temporary SQLite: cold list plus first-page sorting
  329 ms (enumeration 280 ms, attributes 7 ms); reopened snapshot plus sorting
  29 ms; same-process paging 9 ms. These are not full startup, UI paint, cold
  NAS/server-cache measurements or qualification of the 100k-file release
  budget. Reproduce: `cargo run -p oxy-core --example browse_latency -- <directory>`.
  Regression coverage includes restart/offline, empty snapshots, incomplete
  indexing, coalesced reads, changed files/XMP, invalidation races and pinned
  paging. `scripts/browser/browse-startup.browser.js` verifies six App/IPC UI behaviors
  with controlled responses, including loading counts and snapshot/offline states.

  `window.__oxyBrowseDiagnostics` exposes the last 200 real startup records in
  the WebView console: workspace discovery/readiness, native cache/enumeration/
  attributes/sorting/elapsed times, first-page IPC return and the next frame
  after React commit. Repeated progress in the same stage is coalesced so a
  slow scan does not evict its startup milestones. That frame does not prove thumbnail pixels have decoded
  or painted. Native intermediate progress is throttled to ten events/second.

- 2026-09-05: Workspace restoration submits the saved active root first and
  publishes each opened root immediately, without waiting for other roots.
  Pending and failed roots have individual sidebar states. While the saved
  active root is pending, other ready roots can be selected without an automatic
  switch away from the saved directory; late results do not override that
  selection. Import order is preserved and drag reordering is disabled until
  restoration finishes. Deferred-promise tests cover slow/offline roots and
  removing a ready root while another is pending. TypeScript checks, 117
  frontend tests and the production build pass. This removes the all-roots
  publication barrier; it does not prioritize native I/O, change filesystem
  scanning or establish NAS first-page timing. Persistent directory snapshots,
  cold-scan costs and foreground/background contention remain separate steps.

- 2026-09-11: Filmstrip tag labels query existing library assignments only for
  visible or active items. Results share the tag-assignment query cache and are
  invalidated by tag edits; scrolling does not request metadata extraction or
  scan all folder assets. Labels show leaf names with full paths in tooltips.

- 2026-09-05: Disk-backed libraries now use separate read-only WAL connections
  for browsing/tag queries and resource-projection cache lookups. These readers
  do not acquire the writer mutex, and multi-statement asset/directory queries
  use a read transaction to keep completion checks, counts and results in one
  committed snapshot. Index directory/asset writes stop at 256 rows or an 8 ms
  cooperative time slice and fairly hand off the writer mutex after committing.
  The time slice cannot preempt a SQL statement, commit or WAL checkpoint; final
  generation cleanup remains atomic. In-memory libraries retain a single
  connection. Concurrency tests hold an uncommitted writer transaction while
  browsing completes and verify that cache reads also bypass the browsing lock.
  The manual on-disk debug benchmark
  `cargo test -p oxy-core wal_interaction_latency_during_large_index -- --ignored --nocapture`
  sampled 200 foreground interactions during 50k synthetic background asset
  writes: combined visible-page/cache reads P95 0.56 ms / max 1.96 ms, resource
  revision writes P95 35.56 ms / max 53.64 ms. This is backend contention
  coverage, not a release-build UI P95 measurement. Preview/metadata enqueue
  still holds queue state during projection writes; fair writer handoff reduces
  index-induced waiting but does not eliminate those queue-lock dependencies.

- 2026-09-05: Asset indexing now maintains an ordinary SQLite key table mapping
  `(root_path, path)` to a stable FTS rowid. New and changed assets replace FTS
  rows by rowid instead of scanning the entire FTS table on its `UNINDEXED`
  path columns for every asset while holding the shared library connection
  lock. Existing caches migrate their FTS rowids transactionally without a
  filesystem rescan; root removal and stale-generation cleanup remove both
  search records and keys. Migration, changed search terms, overlapping roots,
  and stale-file cleanup have regression coverage. The manual Rust benchmark
  `cargo test -p oxy-core large_library_index_batch_latency -- --ignored --nocapture`
  measured the next 256 complete asset writes at 7.2 / 7.5 / 8.1 ms with
  1k / 10k / 50k records in a debug-build in-memory database. The prior SQL
  microbenchmark took 71 / 688 / 3457 ms for only the 256 missing-record deletes
  at those sizes. These are backend microbenchmarks, not release UI latency
  qualification. Shared-connection contention and whole-directory asset
  collection still warrant measurement on real large folders.

- 2026-09-05: The filmstrip now virtualizes the complete summary range instead
  of mounting every loaded asset beside one large unloaded spacer. A jump into
  an unloaded range renders bounded per-item placeholders and requests sequential
  250-item pages until the loaded range covers the viewport; page completion
  retriggers this check without another scroll event. The browser regression in
  `scripts/browser/filmstrip-pagination.browser.js` mounts the real Loupe with 1,473
  synthetic summaries and delayed pages, jumps across an unfinished page and
  then to the end, and keeps mounted asset buttons below 40 (15 near item 510
  and 10 at the end in the reference Chromium run). Page commits no longer
  rebuild a selection-priority map or reconcile a background schedule for every
  loaded filmstrip item; visible and neighboring items retain their scoped work.
  Metadata enrichment now follows only visible virtual items and commits each
  returned batch to the Zustand mirror in one update instead of requesting a
  whole page and copying the growing record map once per asset. Page and metadata
  projections use React deferred values so scroll input remains urgent while a
  newly returned page is incorporated. Opening does not eagerly fetch additional
  pages. This verifies pagination and bounded DOM behavior in
  Chromium, not native media latency or the release-build timing budgets above.

- 2026-09-04: Fast scrolling now keeps the cheap viewport schedule current
  while filesystem reads and WebView image decode remain paused. Cancelling an
  off-screen React Query also releases its Rust request consumer and removes
  work that has not started and has no remaining consumer, instead of leaving
  a stale preload request in front of a newly visible cold ARW region. Native
  decode that has already begun remains non-preemptive and may finish into the
  rebuildable cache.

- 2026-09-04: RAW thumbnails now preserve LibRaw's size-selected embedded JPEG
  bytes instead of decoding, resizing to exactly 512 px, and re-encoding each
  file. This aligns cold ARW grids with the HEIF embedded-preview fast path;
  non-JPEG embedded images and missing-preview development remain fallbacks. A
  Windows release benchmark of `DSC02905.ARW` improved the 512 request from
  187.6 ms to 12.3 ms. Three real-App cold-cache runs against a 106-file ARW
  folder painted the jumped-to last viewport in 554 ms median / 564 ms P95,
  down from the reproduced 4.11 s. Three cold loupe runs painted the full
  embedded JPEG in 278 ms median / 290 ms P95.

- 2026-09-16: macOS and Linux now build the pinned libheif 1.23.4 from
  `3rdpart/libheif/source.json` with `WITH_FFMPEG_DECODER=ON` and link it
  statically against the pinned FFmpeg libraries, which moved from 8.0.1 to
  9.0.1 in the same change. The workspace dropped the `embedded-libheif` feature,
  so `libheif-sys` resolves libheif through `pkg-config` against the prefix
  `pnpm native:prepare` installs. Windows is unchanged: libheif 1.23.4 from the
  pinned vcpkg revision decoding HEVC through libde265, with no FFmpeg link.
  Before this, the embedded source found no libde265 on a clean macOS host, so
  libheif had no HEVC decoder at all and HEVC HEIC previews only worked through
  the FFmpeg or ImageIO fallbacks.
  Reference measurement, Apple Silicon host, release build,
  `tests/fixtures/DSC00449.HIF` (4672x7008, 10-bit, 4:2:2, six tiles, no
  embedded thumbnail): the in-process libheif `heif_decode_bench` reports one
  `FFmpeg decoder 9.0.1` decoder, 1.23.4, and display-ready RGB8 decode medians
  of 691 ms (default threads), 639 ms at one thread, and 634 ms at all threads,
  with source-depth output at 727 ms. That is a compatibility path, not a
  replacement for the FFmpeg tile session: on the same host and fixture the
  production six-tile JPEG command completes in 332 ms and the composed
  full-frame FFmpeg path takes about 1.0 s when driven by the system FFmpeg
  9.0.1 command line, so the CLI backend remains the
  faster full-resolution producer while libheif gains a working decoder and the
  Linux preview plan stops failing on HEVC.

- 2026-09-16: The repository-owned vcpkg overlay for libheif is gone. Windows CI
  now checks out the vcpkg revision whose curated registry carries the libheif
  1.23.4 port and installs `libheif[core]:x64-windows-static-md` from it, so the
  overlay's port copies no longer need to be kept in sync with upstream. The
  pinned revision replaces the overlay content in both the vcpkg binary and Rust
  link cache keys. This moves Windows from 1.23.3 to 1.23.4, which is a security
  release that fixes three high-severity issues; the Windows media test now
  rejects anything older than 1.23.4. macOS and Linux still used the libheif
  1.23.1 embedded in `libheif-sys` 5.3.1 at that point; the entry above replaces
  that source with the pinned 1.23.4 build.

- 2026-09-07: Windows release builds now install the pinned vcpkg libheif port
  with only its `core` feature. The application discovers HEIF/HEIC/HIF assets
  and uses libde265 for the required HEVC compatibility decode; it does not
  currently discover AVIF assets, so neither the AOM AV1 codec nor the default
  x265 HEVC encoder belongs in the package. This removes both codec builds and
  the AOM static-link workaround from the release path. CI restores the vcpkg
  binary archive before installation and saves it immediately afterward, so a
  later Cargo or packaging failure does not discard the completed native build.

- 2026-09-04: Grid and list rendering now enter a presentation-only phase
  during active scrolling. Virtual rows, cheap summaries, placeholders, and
  already-decoded browser images continue painting, while new filesystem image
  loads, WebView decodes, and viewport preview intents wait until the viewport
  has been idle for 160 ms. Folder open, preview cache lookup/enqueue/wait, and
  preview scheduling commands now move their blocking filesystem, SQLite, and
  queue-lock work onto Tauri's blocking pool; the command executor no longer
  performs those operations inline. The Rust preview data path remains the
  persisted resource-projection table plus SSD artifacts, a four-tier
  coalescing pending queue (`loupe`, `visible`, `nearby`, `preload`), an active
  request map, and two decode workers.

- 2026-09-04: Grid, list, and the loupe filmstrip now rank thumbnail work around
  the current selection when it is visible, otherwise from the viewport center.
  When an item leaves the overscan area,
  React Query stops waiting for it and the Rust-owned pending task is demoted
  to `preload` rather than cancelled, so it can still populate the cache after
  current-screen work. Filmstrip preview warming likewise stops its foreground
  wait and moves on to the new viewport while the former candidate continues
  in the background. Priority changes use a lightweight, bidirectional queue
  update rather than a duplicate blocking preview request. Two bounded preview
  workers keep one slow, already-started decode from stalling the entire visible
  screen; decoder-specific gates continue to enforce their own concurrency
  limits. Frontend schedule snapshots are animation-frame coalesced, content
  deduplicated, and limited to one viewport IPC per 50 ms. Background ordering
  is constructed after a 150 ms debounce and limited to one IPC per 200 ms;
  each scope permits only one bridge request in flight.

- 2026-09-04: Adopted Rust-owned versioned resource projections for metadata
  and image state (ADR 0008). Selected, visible, filter, and background work
  share stale-result rejection and priority semantics. Pending and in-flight
  requests for one resource revision coalesce in Rust; frontend stores only
  render mirrors and WebView preload results rather than competing authorities.
  Metadata source observation stays off the UI thread, and directory listing
  remains cheap. Accepted projections and their WAL-ordered observation revisions
  are persisted in SQLite, allowing restart cache hits and preventing late results
  from another database connection from overwriting newer state. Migration
  measurements continue to enforce the existing first-page and selected-preview
  budgets.

- 2026-09-04: Restored progressive HEIF loupe tiles on a Windows cold full-image
  cache miss after the single full-JPEG display path regressed perceived loading
  to about two seconds. The embedded JPEG remains visible immediately; the first
  full decode paints tiles as they arrive and still writes the source-derived
  JPEG for later warm loads. Three Windows release backend runs measured a
  569 ms median first tile and 797 ms median completion. macOS retains its
  separately qualified ImageIO source-to-full-JPEG path.
- 2026-09-03: Loupe filmstrip visibility now drives a sequential frontend
  warmup of the same first-stage render query used by the main image, followed
  by explicit WebView image decode. Every frontend image queue shares one
  selection-centered ordering: the active image, its nearest right neighbor,
  nearest left neighbor, remaining images to the right, then remaining images
  to the left. Full RAW/HEIF work
  remains selection-driven, and a prepared image becomes the loupe's visible
  layer immediately instead of flashing through the empty fallback.
- 2026-09-04: Review flags join the fingerprinted metadata projection without
  adding work to folder open. Visible-item enrichment now publishes flag,
  `xmp:Rating`, and `xmp:Label` together from the same parse.
- 2026-09-03: Grid metadata enrichment and rating/color filtering now share a
  fingerprinted in-memory projection cache. Switching on a metadata filter
  reuses rating and color labels already parsed for visible assets and parses
  only cache misses; metadata edits and explicit directory refreshes invalidate
  the affected entries. Metadata filtering publishes matching assets after each
  32-item parse batch, so grid, list, filmstrip, and loupe update progressively
  instead of waiting for the complete directory pass.
- 2026-09-03: A same-machine, same-fixture release E2E sweep tested macOS
  ImageIO full-resolution HEIF publication at 512 / 1024 / 2048 / 4096 / 8192
  px per RGBA tile, with ten measured runs per size after warmup. Median
  first-tile times were 342.5 / 354 / 356.5 / 392.5 / 434 ms; p95 values were
  356 / 385 / 403 / 406 / 502 ms. Median all-tile times were 446.5 / 444.5 /
  430 / 451.5 / 434 ms; p95 values were 467 / 472 / 482 / 477 / 502 ms.
  Backend-only medians improved monotonically from 412 ms at 512 px to 324.5
  ms for the single 8192 px response, but protocol transfer and Canvas paint
  erased that gain. Since selected-image responsiveness prioritizes the first
  useful full-resolution region and stable tail latency, macOS retains 512 px
  center-first tiles. Windows retains its separate 1024 px fallback and its
  faster six-source-grid JPEG path. Larger macOS tiles are not a proven preview
  acceleration for this fixture.
- 2026-09-03: A follow-up macOS payload experiment compared the retained RGBA
  transport with quality-90 JPEG tiles encoded directly to memory by ImageIO.
  Ten release backend runs per variant found that 512 px RGBA published 124.9
  MiB in 44.02 ms median, while JPEG reduced the payload to 0.6 MiB but raised
  completion to 106.40 ms. JPEG at 1024 and 2048 px published about 0.5 MiB in
  96.35 and 93.14 ms respectively; median first-tile times were 28.61 and
  35.18 ms versus 26.26 ms for RGBA. A pure-Rust JPEG encoder was substantially
  slower still. The existing RGBA E2E measurements leave only about 35 ms
  between backend completion and all-tile paint, less than ImageIO JPEG's
  roughly 49-62 ms added backend cost even before WebKit decodes the JPEGs.
  JPEG therefore provides a major byte-volume reduction but is not retained as
  the macOS default for this fixture. Attempts to rerun the packaged E2E with
  the experimental encoder were blocked by the independent harness startup
  issue where the WebKit content process terminated before writing a report.
- 2026-09-03: A second follow-up tested the missing non-tiled case: ImageIO
  decoded and sharpened the full `DSC00449.HIF`, encoded one quality-95 JPEG,
  and published it as a single session payload. Across ten release backend
  runs, the JPEG payload was about 0.5 MiB and total publication measured 81.05
  ms median (79.89 ms minimum), including a temporary-file write and read
  representative of a persistent cache. The same-machine 512 px RGBA control
  published 140 tiles totaling 124.9 MiB in 45.35 ms median (42.65 ms minimum),
  with first-tile availability at 27.26 ms median. One full JPEG therefore cuts
  the payload by roughly 250x but adds about 36 ms before any full-resolution
  pixels can be drawn. The packaged E2E again terminated its WebKit content
  process during application startup, before HEIF decode, so browser fetch,
  JPEG decode, and paint latency were not measured and must not be inferred
  from these backend results. The experiment supports a warm persistent JPEG
  cache, not replacing the cold progressive RGBA path.
- 2026-09-03: Sony HIF grid/list/filmstrip thumbnails now use the camera's
  embedded 160x120 MJPEG item directly instead of requesting a rigid 512 px
  preview and launching FFmpeg for the 1664x1088 HEVC auxiliary image. The
  `SHIF`-gated fast path scans only the first 2 MiB, validates the JPEG, and
  injects EXIF Orientation so WebView2 rotates the original compressed bytes
  without pixel re-encoding. On Windows the `thumbnail` and loupe `preview`
  levels both reuse this 160 px artifact; only full tiles begin when the image
  is opened. Ten cold-cache
  release runs of `DSC00449.HIF` measured 12.6 ms median and 10.5 ms minimum,
  versus about 383 ms median for the former FFmpeg 512 px path. Because this
  path runs before the HEVC decode gate, sidebar scrolling is no longer
  serialized behind full-image work.
- 2026-09-03: Replaced pixel-sized progressive UI stages with the semantic
  `thumbnail → preview → full` render graph (ADR 0006). The IPC now carries a
  `RenderLevel` only; `oxy-media` owns platform/format decoder and size policy.
  Windows Sony HIF `thumbnail` and `preview` resolve to the same embedded
  160×120 artifact and React Query cache key, while `full` remains the tile
  session. A loupe can raise a shared pending thumbnail request to foreground
  priority in place, preserving scheduler ordering without a duplicate decode.
- 2026-09-03: Direct Windows process/GPU-engine sampling of Sony Imaging Edge
  Viewer while switching among three 7008x4672 Sony HEIF 4:2:2 files found a
  CPU decode path on the reference workstation. `Viewer.exe` loaded Sony's
  private `sonyhevd.dll` plus D3D11, but image switches drove about 254-318%
  process CPU while the only attributable GPU activity was 0.08-0.10% on the
  3D engine. No Video Decode, Video Processing, or Compute engine activity was
  recorded. D3D11 is therefore used for presentation on this configuration,
  not as evidence of HEVC hardware decode. Matching Sony's interaction latency
  should prioritize independent camera previews, parallel tile decode, cache
  reuse, and avoiding full-frame RGBA intermediates; GPU decode remains an
  optional, fixture-qualified backend rather than a requirement.
- 2026-09-02: Windows HEIF progressive preview now uses a sufficiently large
  independent camera-rendered stream through FFmpeg before falling back to a
  full libheif decode. Three cold, packaged-app E2E runs of `DSC00449.HIF`
  measured 542 ms median to paint the 512 px preview (524 ms minimum), down
  from a 2.74 second decoder median and effectively matching the recorded
  537 ms macOS median for the same fixture. With the full-resolution session
  starting in parallel (and yielding to the preview through the decode gate),
  a later three-run cold check measured 563 ms median and 597 ms p95. The
  isolated release preview decoder measured 345 ms median with a warm
  executable and 451 ms on its first invocation.
  The 4096 compatibility path and full-resolution tile publication remain
  slower than macOS and are tracked separately; the interactive first-preview
  budget is now met on the reference Windows machine.
- 2026-09-02: Windows full-resolution HEIF no longer uses FFmpeg's slow
  `xstack` filter. FFmpeg decodes and color-converts the six source tiles in
  parallel, crops, rotates, and sharpens them independently, and now delivers
  the six source-grid components as high-quality JPEG tiles. This avoids a
  131 MB assembled RGBA frame and 35 raw WebView2 transfers. Five isolated
  release runs of `DSC00449.HIF` measured 643 ms median to the first tile and
  671 ms for all tiles, down from 2.15 and 2.54 seconds respectively and below
  the recorded 756 ms macOS all-tile result. The final three-run packaged-app
  E2E check measured 1098 ms median to first paint and 1146 ms to all tiles
  (702 ms backend median), down from 1206/2027 ms for the raw-tile path. An
  earlier three-run set reached 1018/1061 ms, showing some process-start
  variance. End-to-end is still above the recorded 505/756 ms macOS result,
  but full-image completion is now about 44% faster than the prior Windows
  implementation.
- 2026-09-02: A paired 100% display check opened the byte-identical
  `DSC02948.ARW` fixture in Sony Imaging Edge Viewer and OxyViewer. After
  viewport registration, Sony's sampled crop averaged RGB
  `157.66 / 132.79 / 118.30`; OxyViewer's near-full embedded-JPEG path averaged
  `158.52 / 134.48 / 120.68`. The per-channel mean difference stayed below
  3/255 and luminance structure correlation was 0.952. The comparison also
  caught a stale packaged app still serving an older 6240x4168 LibRaw-developed
  cache; the current package reports and displays the camera-rendered
  6192x4128 JPEG. Visual acceptance must therefore use the newly built app,
  the same source bytes, 100% zoom in both viewers, and an aligned image region.
- 2026-09-02: RAW loupe entry now requests the 4096 stage directly instead of
  first decoding and re-encoding a 512 px image. The full-detail stage reuses
  a camera-rendered embedded JPEG when both edges cover at least 90% of
  LibRaw's source dimensions, avoiding a CPU-heavy full demosaic during zoom.
  On the repository Sony fixtures, `DSC00529.ARW` exposed 7008x4672 in 13 ms
  and `DSC02948.ARW` exposed 6192x4128 in 11 ms; the former unconditional full
  development historically took 23.75 seconds.
- 2026-09-02: HEIF loupe zoom now uses the full-image dimensions rather
  than the 512 px placeholder's natural size. A displayed 100% therefore maps
  one source pixel to one CSS pixel and 400% is a true four-times pixel zoom.
  HEIF full-resolution display tiles also receive an optional mild luma
  unsharp mask, enabled as the default Standard setting to match Sony Imaging
  Edge Viewer edge definition without modifying source files or caches. macOS
  uses Accelerate/vImage for the full-frame convolution before tile slicing,
  so neighboring samples cross tile boundaries. Three Debug runs on the NAS
  `DSC00518.HIF` fixture measured 36-52 ms ImageIO decode, 42-49 ms sharpened
  tile publication, and 78-101 ms backend total.
- 2026-09-03: The active HEIF loupe path uses the embedded JPEG as a temporary
  base layer, then replaces it with one full-resolution JPEG converted directly
  from the source HEIF. Canvas tile events and `oxy-media://` tile transfers are
  no longer started by the frontend. On macOS, the full conversion stays inside
  ImageIO (`CGImageSource` to JPEG destination), so the former 125 MiB Rust RGBA
  re-encode is not part of cache generation.
- 2026-09-01: The former HEIF loupe tile path used the 512 px JPEG only as a temporary
  base layer. On macOS, HEIF preview JPEGs are encoded by ImageIO and
  the global decode permit is released after decode, before JPEG encode and
  cache sync. Full-tile publication converts the decoded image to RGBA once
  and copies contiguous rows into tiles. On the reference Mac against
  `<NAS_FIXTURE_DIR>/DSC00463.HIF`,
  the optimized Debug backend measured about 46 ms ImageIO decode and 31 ms
  tile publication, versus the previous in-app 308 ms and 1363 ms. A real
  cold loupe run painted its first tile in 505 ms and all tiles in 756 ms while
  grid/filmstrip thumbnail work was active. The former concurrent 4096 request
  (about 7.5 s including queue wait) is no longer issued.
- 2026-06-10: grid/list rendering uses TanStack Virtual and browser interaction
  checks passed for selection, search filtering, inspector updates, and loupe
  switching.
- 2026-06-11: RAW thumbnail extraction now selects the smallest embedded LibRaw
  preview that satisfies the requested size instead of always decoding the
  largest preview. Cache JPEG encoding also avoids an unconditional full-image
  RGB copy.
- 2026-06-11: RAW loupe previews now preserve a suitable embedded JPEG instead
  of decoding, resizing, and re-encoding it. Loupe rendering requests a 512 px
  preview first and upgrades to 4096 px after the first stage is available.
  Before this change, the measured ARW 512 px path was about 120 ms; HIF Quick
  Look took about 250 ms at 512 px and 590 ms at 4096 px.
  Release-build fixture results on the reference Mac:

  | Fixture | 512 px cold | 4096 px cold after 512 px | 4096 px warm |
  | --- | ---: | ---: | ---: |
  | `DSC00529.ARW` | 100 ms | 7 ms | 0.03 ms |
  | `DSC02948.ARW` | 85 ms | 11 ms | 0.03 ms |
  | `DSC00511.HIF` | 261 ms | 753 ms | 0.04 ms |
  | `DSC00526.HIF` | 226 ms | 666 ms | 0.04 ms |
- 2026-06-11: RAW loupe viewing now starts full-resolution LibRaw development
  after the progressive preview is available. Full development uses a separate
  cache and decode lane, does not count against the 800 ms cold-preview budget,
  and keeps the preview visible until the full-resolution JPEG has loaded. A
  release fixture run for `DSC00529.ARW` took 23.75 seconds and produced an
  output matching LibRaw's full reported dimensions.
- 2026-06-11: Full RAW loupe output now avoids full-strength FBDD pre-demosaic
  noise reduction, applies modest output sharpening, and renders zoomed images
  at their target CSS dimensions instead of scaling a fit-sized composited
  layer. This improves fine-detail inspection at high zoom.
- 2026-06-11: Selected HEIF/HIF images now request a full-detail stage after
  the 512 px and 4096 px progressive previews. The primary libheif image is
  decoded in a dedicated lane and cached as a color-profiled 16-bit SDR PNG;
  HLG/PQ inputs are tone-mapped to SDR. macOS uses an 8192 px Quick Look result
  when the packaged HEVC decoder rejects the stream, avoiding the previous
  unconditional 4096 px ceiling.
- 2026-06-12: HEIF preview generation now follows nomacs' fastest useful
  behavior: prefer container thumbnails before primary-image decode, accept an
  undersized embedded thumbnail as the immediate progressive stage, cache
  preview JPEGs, and serialize different preview sizes for the same source to
  avoid duplicate concurrent HEVC decodes. Preview JPEGs use a direct 8-bit
  RGB decode path; high-bit-depth color-managed processing remains isolated to
  the later full-detail stage. An experimental all-tile path was removed
  because it decoded every tile sequentially and did not reduce HEVC work.
- 2026-06-13: HEIF decode work is now globally single-flight with interactive
  priorities: the current loupe image first, visible grid/filmstrip thumbnails
  second, and nearby overscan thumbnails last. Grid and filmstrip HEIF
  thumbnails also use a cancellable priority queue, so requests that have not
  started are discarded or reprioritized as visibility changes instead of
  continuing after navigation.
- 2026-09-03: Active list filters no longer stop same-directory cache warming.
  A separate cheap, unfiltered paged query supplies hidden candidates to a
  sequential `preload` lane. It submits only one item at a time below nearby
  overscan priority, so loupe, visible, and nearby requests continue to jump
  ahead while non-matching images eventually warm in the background.
- 2026-06-14: libheif preview decoding now uses size-based thread limits. Grid
  thumbnails use one codec/library thread, while larger progressive previews
  receive modestly higher limits, preventing background browsing from
  saturating macOS CPU cores.
- 2026-06-14: macOS HEIF thumbnail, 4096 px preview, and full-resolution tile
  sessions now prefer the native ImageIO decoder and fall back to FFmpeg or
  libheif. ImageIO may use the platform media stack internally, but is reported
  as unknown acceleration until GPU use can be verified. The reusable
  `heif_display_bench` binary measures cold 512/4096 previews, first full tile,
  and all-tile publication. On the reference Mac, three release runs of
  `DSC00449.HIF` measured 537 ms median for a cold-cache 512 px preview and
  565 ms for 4096 px. After those preview runs had warmed the system decoder,
  full-resolution ImageIO decode took 9-27 ms, the first center tile arrived
  in 13 ms median, and all tiles were published in 74 ms median. The remaining
  measured costs are preview JPEG cache writing and frontend per-tile transfer.
- 2026-06-12: A clean release-mode libheif benchmark was added at
  `crates/oxy-media/src/bin/heif_decode_bench.rs`. On the Windows reference
  machine, `tests/fixtures/DSC00449.HIF` is 4672x7008, 10-bit, and has no
  embedded thumbnail. libheif 1.23.0 reports only the libde265 1.1.1 decoder.
  Full-resolution display-ready RGB8 decode measured 2.51 seconds median and
  2.30 seconds minimum; tight pixel copying added about 32 ms. One, default,
  and 24 codec threads performed nearly identically. The current libde265
  backend therefore cannot meet a one-second full-resolution target for this
  fixture; reaching it requires evaluating a faster or hardware-accelerated
  HEVC decoder such as libheif's FFmpeg decoder.
- 2026-09-02: The first release run of the generated 100k-entry directory E2E
  scenario measured about 18 ms for `open_folder`, but about 2.2 s before the
  first 250-item page returned and about 2.3 s to the first-page paint. The
  300 ms gate is intentionally failing until directory paging avoids this
  synchronous scan.

## RAW Pipeline Findings

nomacs' [current RAW loader](https://github.com/nomacs/nomacs/blob/adb8c789a52205a6ae931af8102b987e2fd359ed/ImageLounge/src/DkCore/DkBasicLoader.cpp)
confirms the main fast path used here: try metadata
and LibRaw embedded previews first, then develop RAW pixels only when the fast
preview is unavailable or explicitly not requested. Its surrounding thumbnail
and image-loader architecture also:

- checks memory and disk thumbnail caches before decoding;
- coalesces duplicate thumbnail requests and supports cancellation;
- prioritizes the current image and preloads the next image within a memory
  budget;
- allows a suitable larger cached thumbnail to satisfy a smaller request.

OxyViewer now follows the embedded-preview fast path and progressive loupe
display. Coalescing, up-tier cache reuse, and scoped priority scheduling have
landed since the original investigation. Remaining improvements are:

1. Add fixture-backed timings for embedded-preview extraction, half-size
   development, resize, JPEG encode, and warm-cache lookup beyond the current
   end-to-end fixture budget test.
2. Add cooperative cancellation checkpoints to the expensive development path;
   current scheduling can reorder pending work but does not preempt native decode.
3. Extend the initial macOS Core Image/ImageIO/LibRaw comparison to additional
   camera vendors and verify color, orientation, detail, and browser paint time.
4. Increase thumbnail concurrency only after measuring memory and storage
   pressure. The current single thumbnail lane protects against many concurrent
   half-size RAW fallbacks.
5. Evaluate RawSpeed/OpenMP only for the measured half-size fallback bottleneck;
   neither improves the normal embedded-preview path.

- 2026-09-06: Compared cache-ready output for the same 42 MiB, 4672x7008 Sony
  ARW over five serial runs on the reference Apple Silicon Mac. Warm medians at
  512/4096/full were 350/1381/1619 ms for ImageIO, 455/704/530 ms for Core
  Image RAW, and 661/4298/15125 ms for LibRaw development. Quick Look measured
  221/4267/8840 ms but produced 275 KiB/52 MiB/148 MiB PNG artifacts, so it was
  removed from production planning because it does not satisfy the JPEG cache
  and transport contract. The measured macOS fallback order is ImageIO -> Core
  Image -> LibRaw for 512, and Core Image -> ImageIO -> LibRaw for 4096/full.
  These figures measure native decode, scale, JPEG/PNG encode, and file output;
  they do not include WebView decode/paint and are not yet a multi-vendor
  fidelity qualification.
- 2026-06-12: Full-resolution HEIF display now has a cancellable tile session
  boundary and keeps the 4096 px preview visible during compatibility decode.
  The portable libheif/libde265 backend does not meet the `<1s` hardware target;
  native adapters must only be enabled after cold-load P95 qualification on
  real GPU runners.
  On the current Windows workstation, `DSC00449.HIF` (4672x7008, 10-bit) took
  2.60 s for the fastest full RGB8 libheif/libde265 run; native decode and copy
  took 3.06 s. This is the compatibility baseline, not an acceptance result.
- 2026-06-12: The Windows WIC HEIF adapter now probes installed codecs and each
  selected file before use, then falls back to libheif with stage-specific
  diagnostics. The reference workstation enumerates a WIC HEIF decoder, but it
  rejects `DSC00449.HIF` while opening the decoder with `0x88982F8B`; that
  fixture therefore remains on the compatibility backend. WIC GPU use cannot
  be verified through its public API and is reported as unknown.
- 2026-06-12: Added the minimal `heif_gpu_probe` FFmpeg experiment for Windows
  HEIF hardware paths. The Sony fixture stores its 7008x4672 primary image as
  six HEVC Rext 10-bit 4:2:2 tiles. Intel UHD 770 QSV genuinely decodes these
  tiles into GPU surfaces and can compose them with `xstack_qsv`. The reusable
  probe measured 0.76 s for decode plus GPU composition and 0.95 s for complete
  BGRA readback, with about 1.46 GB peak RSS. RTX 4090 NVDEC rejects the chroma
  format, while D3D12 creates a device but falls back to software output.
  FFmpeg's software HEVC decoder decoded, composed, converted, and copied the
  full RGBA frame in 0.48 s, making FFmpeg software the fastest measured
  Windows backend for this fixture despite the available sub-second QSV path.
- 2026-06-12: The FFmpeg software experiment is now a production HEIF session
  backend. It reads tile-grid offsets dynamically through `ffprobe`, composes
  and crops the primary image, applies display orientation, emits RGBA8, and
  falls back to libheif if probing or decoding fails. Release packages that
  enable this backend must bundle compatible `ffmpeg` and `ffprobe` binaries.
  Release builds now prepare the pinned standalone `oxy-ffmpeg` / `oxy-ffprobe`
  pair; see [FFmpeg packaging](FFMPEG_PACKAGING.md). Discovery performs no new
  eager process launch or folder indexing.
- 2026-06-15: Unified the preview pipeline across RAW/HEIF/TIFF (ADR 0005).
  Every format now flows through a single `oxy_media::preview` dispatcher and
  a shared two-tier scheduler: the frontend `previewQueue` orders pending
  requests `loupe > visible > nearby > preload` (four-level weights via
  `priorityWeight`) and drops requests that scroll out of view before they
  start; the backend `DecodeGate` (generalized from `HeifDecodeGate`) applies
  the same ordering to waiters but never preempts a running decode. RAW
  thumbnails now participate in priority scheduling for the first time
  (previously three FIFO mutex lanes). Cache format is unified to 8-bit JPEG:
  HEIF full resolution switched from 16-bit PNG (`libheif-1.23-sdr-v1`) to
  8-bit sRGB JPEG with embedded ICC (`heif-sdr-jpeg-v1`, via
  `write_srgb_jpeg`); `write_jpeg_atomically_with_icc` is available to all
  decoders. Up-tier reuse (`larger_cached_preview`) generalizes the former
  HEIF-only path to any backend tag, so a cached 4096 px or full-resolution
  JPEG can satisfy a 512 px request without re-decoding. RAW full
  development stays on its own `RAW_FULL_DECODE_LOCK` lane (not the gate) so
  multi-second develops never block thumbnail decoding. Performance budgets
  for cache hits and cold previews are unchanged in shape; the unified JPEG
  cache is expected to be faster on cache write and equal or faster on hit
  versus the prior PNG path.

## Loupe switching cache policy (2026-09-05)

The loupe immediately reuses decoded full, preview, or thumbnail artifacts,
then upgrades through the existing progressive stages. Empty loupe frames use
an unchanging neutral background; focus regions wait for the selected image's
loaded dimensions. Browser resources use LRU retention, with soft protection
for the selection and two neighbors on each side. The 1,024-entry / 512 MiB
limits remain hard limits, including when protected images exceed the budget.
Filmstrip preview warming uses two cancellable workers, ordered by selection,
navigation direction, nearest neighbors, then the visible strip. A virtualized
thumbnail remount paints an already decoded browser resource even while cold
loading is paused, and revisiting it refreshes its LRU position. Full-resolution
generation remains selection-driven. Native decode concurrency is unchanged.
These are scheduling and presentation changes, not new measured NAS latency
results; cold/warm rapid switching and reverse navigation still need fixture
qualification against the budgets above.

The Windows HEIF loupe thumbnail and canvas are sibling React nodes and must
use distinct layer-prefixed keys. Reusing the asset ID for both leaves orphan
thumbnail nodes after selection changes, displaying a previous photo over the
current one. `scripts/browser/loupe-switch.browser.js` exercises the real Loupe with
nine forward/reverse selections and verifies one thumbnail, one canvas, and
the current source after each switch. This checks reconciliation correctness,
not native decode latency.


## Media cache final local verification (2026-09-08)

The parent agent directly rebuilt the release app and ran each route three times
with runner-owned isolated data/cache after the final fixes. Median / observed
P95 (the maximum of only three samples), in milliseconds:

| Route | First preview | Additional observation |
| --- | --- | --- |
| JPEG cold | 57 / 63 | Original-file resource; no managed copy |
| JPEG warm | 53 / 71 | Original-file/OS cache route, not a managed-cache claim |
| RAW cold | 53 / 61 | `DSC00529.ARW` |
| RAW warm | 41 / 43 | Persisted-artifact warmup and measured cache-hit provenance required |
| HIF cold | 45 / 48 | First tile 332 / 334 |
| HIF warm tiles | 39 / 39 | `cachedArtifact`; first tile 232 / 235, all tiles 537 / 538 |

All six preview gates passed. The 150 ms warm budget is not a claim about full
tile completion. A restored projection now reports this request's validated cache
hit rather than replaying old decoder timing/provenance. An earlier warm-RAW run
failed that provenance gate, exposing the missing restore diagnostic; it was fixed
and all three fresh runs passed rather than weakening the gate.

The macOS batch-attribute 100k cold run recorded 637 / 197 / 195 ms first-page
paint (median 197, observed P95/max 637), with enumeration median 100 ms including
attribute acquisition and final pairing median 12 ms. The 637 ms sample was an
initial enumeration outlier, not discarded. There is no historical baseline
comparison or tail-latency qualification. The owner subsequently made 300 ms a
reference target rather than a strict completion gate for this cache task.

`HeifTileCanvas` starts sessions after one microtask rather than waiting for a
requestAnimationFrame that an occluded WKWebView can suspend. Tests keep all RAF
callbacks undelivered and verify StrictMode starts one session, cancellation,
late-listener cleanup and direct-artifact resource leasing. Native sRGB JPEG
outputs now receive explicit ICC APP2 metadata when ImageIO omits it, with a 64 KiB
in-place shift buffer and no pixel re-encoding; real HIF Full/RAW fixture tests
verify the result. Windows/Linux native behavior remains unqualified because the
owner did not provide runners. Rust protocol budgets cover materialization only,
not buffers retained by Tauri/WebView after handoff; no total-process peak-memory
or cross-platform scrolling-latency claim is made by these samples.


## Resource registry lifecycle qualification — 2026-09-09

The resource-budget follow-up uses 512 production registry entries and encoded
memory `max(1 GiB, RAM / 8)`; this 16 GiB macOS machine reported 2 GiB. Protocol
materialization stays independently capped at four responses / 128 MiB. These
limits do not bound total process/WebView memory. The injected 128 MiB test fills
four 32 MiB resources, rejects another byte, releases/evicts one and successfully
reuses its reservation. File/staged entries consume zero encoded bytes, with
staged disk usage reported separately. No active UI/read lease is forcibly evicted.

Native pressure runs use the production UI, portrait grid density and overscan,
600 distinct JPEG paths in each grid/list fixture, and 80 distinct hardlinked HIF
paths with rapid selection followed by eight required Full image load events.
They perform concurrent protocol reads during cache clear and prune, then wait
11 seconds to cover publication-grace expiry and a UI heartbeat. Reports are in
`tests/perf/.reports/resource-stress-*.run*.json`; stderr is captured alongside.

| Scenario | Actually painted | Peak entries | Settled entries / displayed | Peak encoded bytes |
| --- | --- | --- | --- | --- |
| Dense grid | 600 distinct JPEGs | 70 | 40 / 40 | 0 |
| List | 600 distinct JPEGs | 28 | 19 / 19 | 0 |
| HIF loupe (three runs) | Eight required Full loads per run after 80 selections | 31 / 32 / 32 | 24 / 20 in all runs | 16,660 / 16,660 / 8,330 |

All pressure runs passed with no budget exhaustion. HIF runs finished in
44.4 / 47.6 / 47.7 seconds, including the 11-second settle wait. Settled encoded,
staged and materialization counters were zero in all three runs. The JPEG fixtures
are synthetic and HIF paths share one source image's contents; this exercises
resource identities and lifecycle pressure, not a diverse-format decode corpus
or a scrolling frame-time distribution. Windows/Linux native validation remains
outstanding under the previously agreed environment limitation.


The final release build also passed three runs of each existing preview gate.
Median / observed P95 (maximum of three samples), in milliseconds:

| Route | First preview |
| --- | --- |
| JPEG cold | 46 / 58 |
| JPEG warm | 53 / 57 |
| RAW cold | 54 / 64 |
| RAW warm | 41 / 46 |
| HIF cold | 53 / 57 |
| HIF warm tiles | 40 / 43 |

Warm RAW required persisted-artifact provenance; warm HIF required
`cachedArtifact` and all tiles painted (538 / 540 ms). All six cold 800 ms / warm
150 ms first-preview gates passed. These are local samples, with no historical
baseline regression claim. The test runner closed each owned native instance.

### Windows session tile and full-cache separation (2026-09-10)

Windows FFmpeg sessions publish JPEG tiles directly, including display sharpening.
A matching full cache is now presented directly: Display when sharpening is enabled,
None when disabled. Cache hits do not apply sharpening again.

After tile publication, foreground admission is released and completion is emitted.
A cancellable dwell and independent cache lane admit assembly of the actual display
tiles; Arc references avoid copying their compressed payloads. Compatible JPEG tiles
now use statically linked libjpeg-turbo 3.2.2 coefficient stitching with fixed Huffman
tables. Output plus largest input coefficient arrays and 8 MiB headroom must fit
256 MiB. Unsupported formats use the background pixel fallback (256 MiB canvas);
corrupt/incomplete inputs fail without publication. Neither path reopens HIF for a
second decode. The subsequent cache check never triggers generic full generation.
See [HIF acceleration TODO](tasks/hif-performance-plan.md) and the linked reports.

The earlier isolated pixel-baseline run on DSC01443.HIF painted all six cold tiles
(backend 665 ms), with the background Display full artifact appearing about 45 s later.
After restarting the app, full request → cache hit was 23.6 ms and full request →
image load was 120.6 ms, without a tile session. These are single-run checks, not
p50/p95 budget certification; raw cold/warm reports are linked from the TODO.

After DCT integration, six Release WebView runs (three local HIF files × two rounds)
completed cold tiles, persisted Display JPEG, and reopened via full artifact without
tile decoding. Median DCT encode was 459 ms (444–483 ms), cache commit 27 ms
(25–93 ms), and full request → warm image load 96 ms. Disk cache was observable
1.24–1.46 s after all tiles painted, including the existing one-second dwell.
Native app peak working set was 262–264 MiB (excludes FFmpeg/WebView children).
Three production files passed independent comparison of all 98,224,128 coefficients
per image. Concurrent next-selection p50/p95 and cross-platform fixture matrices
remain follow-up measurements; see the TODO for raw records and validation limits.

### Windows first-tile visibility (2026-09-11)

Cold debug WebView2 checks with DSC03306.HIF confirmed six FFmpeg JPEG tiles,
with no full artifact cache hit. Before the fix, the first-tile frame callback
observed a hidden Canvas with four of six tiles drawn: React had not committed
the asynchronous visibility update. The first successful tile now synchronously
commits visibility and image geometry when compatible with the preview; conflicting
geometry still waits for the complete canvas. A repeat observed a visible Canvas
with three of six tiles drawn, first tile at 1208 ms and all tiles at 1261 ms after
selection. These single debug runs verify progressive visibility, not release
performance budgets. These debug checks preceded the streaming FFmpeg change
recorded in the historical verification log above.

### Independent loupe and thumbnail workers (2026-09-11)

Full requests, including HEIF tile sessions, now use an independent two-worker
loupe queue. Thumbnail extraction has its own CPU-sized queue and decode gate.
Loupe starts full immediately and only observes an already cached thumbnail base.
Selection epochs reject late admission; selection changes cancel pending/running
full work. FFmpeg children are killed and reaped on cancellation, and LibRaw uses
its progress callback. Native APIs without cancellation hooks must return before
their cancelled result can be discarded.

One local Windows Release WebView run of each HIF scenario passed with the real
DSC00449.HIF fixture. Cold first preview was 81.2 ms (800 ms budget), embedded
thumbnail backend work 18 ms, and first tile 1096 ms. The stress scenario switched
80 distinct paths at 120 ms intervals, then revisited eight: every full presentation
painted, observed at 843–1060 ms by the 100 ms polling probe. It also passed reads
before/during/after cache clear and settled to 32 registry entries for 33 displayed
images. Filmstrip moving-readiness checks passed. These are single-run checks with
copies of one HIF, not a diverse-format corpus or a historical speedup comparison.

The maintenance check exposed a Windows path-spelling mismatch between publishers
and maintenance: canonical-prefix differences produced different disk-lease hashes.
Cache roots now canonicalize consistently; the regression test and live cache-clear
reads both pass. Frontend checks/build and all 177 tests, Rust formatting, workspace
Clippy and workspace tests passed. No real RAW visual run was available. The local
Release executable used a system FFmpeg override; the repository packaging wrapper
initially could not rebuild bundled FFmpeg because MSYS2 was absent. The subsequent
standard Windows build installed that toolchain and corrected the recipe's `.exe`
Make targets. Both MSI and NSIS now build successfully. The MSI-extracted application
passed all three HIF scenarios again with PATH empty and no FFmpeg override; cold
first preview was 83.2 ms and first tile 1015 ms. See [packaging verification](research/ffmpeg-packaging-verification-2026-09.md#windows-standard-build-2026-09-11).
All owned native test instances were closed.


## Custom-tag filtering

Explicit custom-tag filters query the current directory snapshot with one batched SQLite
recursive CTE, then apply existing filters and pagination. They do not trigger tag-by-tag
or asset-by-asset IPC, recursive discovery, or metadata enrichment solely for tag counts.
Existing rating/color/flag filters still use their metadata path. Query identity includes
selected IDs and match mode; the UI retains the last successful same-directory result
while updating or reporting an error. Full large-directory tag-toggle and queue-count
qualification remains pending; this is not a new performance-budget claim.

### Explicit person clustering (2026-09-29)

Folder grouping runs only after explicit recognition or “聚类已有结果”, off the UI
thread. It reuses persisted embeddings and performs no image decode.
[Grouping existing features](research/2026-12-29-browse-admission.md#grouping-existing-person-features)
shares foreground admission across reference checks, folder enumeration
and initial file observations. Sustained foreground reads allow an 8 ms
slice after up to 300 ms of waiting. Final source checks and publication
proceed without another wait. At the current limit of 5000 faces, the
dense f32 matrix and compact pair indices require at most
about 200 MB together, excluding vectors and the rest of the process. Cancellation
is checked during source observations, pair scoring, merging and before publication.
Normal folder opening never computes groups or validates every source. Group filters
intersect the current directory snapshot before sorting/paging. Sidebar covers request
ordinary thumbnail resources only while visible; they do not hold full-image pixels.


### Global people projection (2026-09-29)

Reading the people sidebar projects persisted tuples and suggestions; it does not
scan the filesystem or run inference. Group covers load on intersection and review
previews are bounded to 30 instances per page. Explicit auto-grouping retains the
5000-face / approximately 200 MB dense-core bound; selected-person retrieval skips
pairwise clustering. All source validation, model work and scoring stay on workers.
The reference gallery never expands from unconfirmed candidates. Actual UI evidence
and verification limits are recorded in the dated clustering workflow report.

During an explicit person review, Loupe may retain one active AssetSummary while
filtered pages refresh or the reviewed photo leaves the current pending filter.
This does not insert the photo into Grid/filmstrip results, enqueue background
work, or preserve more than one display selection. It prevents transient page
replacement from selecting the first different photo; folder/group changes clear it.

### Full selection and admission

`ResourceService` captures the Full selection before blocking dispatch.
Only `FullPurpose::Selected` changes the path. A neighbor requires an existing
selection and borrows its epoch even at Loupe priority. Neither purpose nor
priority participates in artifact identity. GPUI requests neighbors explicitly.
The Tauri adapter maps its existing Preload convention at command admission,
so its callers must keep speculative Full at Preload.

`LoupePreviews` replaces pending host submissions. The preview queue handles
same-source admission, validation after I/O, consumers and cancellation.
An obsolete consumer cannot move a replacement to the back of its tier.
For a [Full joined after dequeue](research/2026-12-30-gpui-admission.md#a-selected-full-joining-after-dequeue),
the worker samples live waiters before the first media call and again
at an interim upgrade. Both use the original dispatch as the baseline.
Schedule intents change ordering without starting a producer. HEIF base
callbacks belong to the selected consumer. A native call holds its execution
permit until return. Presentation readiness belongs to the host.

On macOS the ImageIO RGBA path checks cancellation after source creation
and again after image creation, before allocating the sRGB draw target.
Both checks run on the caller's thread. A stale result is also rejected on
return. The [HIF replay](research/2026-12-28-imageio-cancellation.md)
measures remaining work after cancellation and admission of the last
selection separately. A system call already in progress can still delay exit.

Core supplies the bounded forward and reverse Full offsets, default count,
limit and excluded video kind in `resources::neighbors`. The contract generator
exports the same finite choices to the WebView. A host resolves positions in
its current Loupe order only after the current presentation is ready. A video
uses a slot and does not extend the window. GPUI stops at an unloaded gap.
The WebView can resolve independently loaded positions on the far side.
Grid burst collapse does not change the filmstrip's order. Only one speculative
consumer runs at a time per host. Scrolling the strip does not change Full
ownership.

A refreshed WebView summary with the same path, asset ID, kind, timestamp
and file size keeps its in-flight neighbor subscription. A changed source
or a move outside the window still invalidates that consumer. Shared
thumbnail requests, render queries, Loupe readiness and HEIF drawables
use the same source fields. A size-only replacement must request a new
presentation even when the path ID and modification time match.
Rust validates the actual source revision at admission. See the
[shared replay and GPUI frame timings](research/2026-12-28-browse-work.md).
