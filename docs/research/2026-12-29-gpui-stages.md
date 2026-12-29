# GPUI Full delivery and summary reads

## Timing the selected Full

Based on `2d3f31a9` with extra bounded events in the existing preview
trace. Run GPUI Release with `quality-check` on Apple silicon using a new
isolated profile per process, local files and warm OS caches. Use
`OXY_PREVIEW_TRACE=1 OXY_PREVIEW_LEASE_TRACE=1 OXY_GPUI_ATLAS=1`.
The screen was locked. All four runs below used the offscreen probe.
All times are in ms, buffer capacities in MiB. These individual observations
locate work and cannot establish display latency.

For `--perf-zoom --offscreen`, the table gives the file order under
`tests/fixtures/cameras`. Cycle Actual after 0, 50, 150 and 500 ms.
Use `node tests/perf/gpui-zoom-report.mjs` on the combined output and trace.

| File | Input | Input time | Host decode | Bytes to pixels | Pixel storage | Input / pixels | Tile delivery | Last send to Full merge |
| --- | --- | --- | --- | --- | --- | --- | --- | --- |
| canon_eos_800d.JPG | Shared | 0.02 | 299.54 | 299.59 | RGB | 9.00 / 68.66 | 47.89 | 9.36 |
| sony_a7r_iiia.JPG | Shared | 0.02 | — | 352.17 | RGB | 8.72 / 120.67 | 148.45 | 20.49 |
| nikon_z50.JPG | Read | 0.36 | 122.03 | 122.06 | Transposed RGB | 8.56 / 59.13 | 40.67 | 6.48 |
| canon_eos_r6.JPG | Read | 0.25 | 95.70 | 95.72 | RGB | 5.18 / 57.11 | 32.07 | 2.38 |
| 2043.ARW | Read | 5.16 | 238.58 | 238.62 | RGBA | 18.98 / 160.89 | 116.02 | 20.96 |
| DSC01419.HIF | Native tiles | — | — | — | — | — | — | — |

The second selection joined the first selection's neighbor worker.
It waited for the existing decode. The RAW row times decoding the
developed JPEG in GPUI, after the separate sensor job. For HIF the
native session delivered tiles directly. Tile delivery includes
conversion and backpressure on the worker. The first send to merge
intervals for the five files were 14.21, 16.48, 4.33, 12.13 and 2.63.
Those intervals overlap tile delivery. Input capacity and pixel
capacity coexist at the end of decode. Neither value accounts for a
codec's internal working buffers. Do not add shared input or moved
tiles to other owners' memory totals.

Use `--perf-rapid --offscreen` and `--rapid` on Nikon Z50, Canon R6,
Canon 800D, Sony FX3 JPEGs and 2043.ARW. The first four selections
ended after 93.28, 83.13, 85.28 and 88.35. They had no Full worker
return event. The last image had 226.74 of JPEG decode and 140.09 of
tile delivery. In separate 500 ms tours, FX3 to R6 consumed prepared
tiles (76.15 MiB) after 4.42 from bytes ready. Z50 to 2043.ARW linked
the original sensor job 19 and measured 226.11 of host JPEG decode.
All 15 selections had end markers. All 11 observed Full workers ended
before selection retirement. No events were dropped and each process
reported zero leases and reads. The six older 30-photo window reports
were byte-identical after reprocessing.

## Repeated input counts

Repeat the FX3 JPEG before selecting `DSC_0293.JPG` on a 500 ms tour.
The offscreen footer counted three input paths, including the repeat.
The final selection was number two. The window footer counts selections.
The old parser rejected this offscreen log. After adjusting only the
offscreen count, the replay retained two timer intervals and one zoom.
The separate GFX 50S II and X100VI repeats also consumed prepared tiles.

## Overlapping summary requests

After a bulk edit of rows 0 through 63, start the sequential cursor at 32
and request the last 32 visible rows. Adding the first 32 dirty rows filled
the 64-row batch. The remaining dirty indices were already covered, but
triggered another tag read and another scan of global usage. Claiming the
overlap before dispatch removes that read. New edits, overflow and stale
results can still schedule work. The two `tag_batch_` tests exercise the
queue separately from the following query measurements.

Replay Release `Tags::summaries` on the first 64 distinct sorted camera
`.JPG` paths in a temporary local WAL database. Compare a 64-row call
followed by the last 32 against the 64-row call alone. Run ten iterations
per arm in each of three warm pairs (AB, BA, AB) in one process. Exclude
setup, result checking and destruction. Check the vocabulary, ordered
assignments and embedded versions, including 32 nonempty versions in
the populated case. No mirror writes or fixture changes were made.

| Database | Two calls P50 / P95 | One call P50 / P95 |
| --- | --- | --- |
| Empty | 144 / 164 µs | 86 / 89 µs |
| 2,000 labels, 100,000 synthetic assignments | 45.73 / 46.39 ms | 22.89 / 23.09 ms |

Populated pair means were 45.73, 45.79, 45.74 ms and 22.98, 22.97,
22.85 ms. The saving applies to this overlapping worker workload. It
does not measure the time from an edit to a displayed frame.
