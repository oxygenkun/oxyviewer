# GPUI memory and TIFF zoom

On December 30, start with `d02ba79e` on a 16 GiB M1 Mac. The console
was locked. All timings below use isolated GPUI Release sessions on local
APFS, with no forced filesystem cache eviction. Offscreen timing measures
the response of the application and viewport coverage. The display and
the user's input device are outside this measurement.

## RGB memory during predecode

For a distant JPEG the worker estimated seven bytes per pixel plus the
compressed input. Other formats could pass with room for just the BGRA
output even when their Full artifact decoded to RGB. The original test
failed on the second TIFF tile when the available budget shrank by one
byte. The new check uses the two actual buffer capacities as soon as the
layout is known and repeats before each tile.

| Nikon Z6 Full | Bytes |
| --- | ---: |
| Compressed input | 26,960,927 |
| RGB allocation | 73,011,456 |
| All BGRA tiles | 97,348,608 |
| Required during conversion | 197,320,991 |
| Space left in the test | 98,117,632 |

In `distant_camera_tiff_skips_tiles_when_only_output_fits`, reading the
real artifact and decoding the RGB source succeeded. The worker declined
the first tile. This avoids allocating the 97,348,608 bytes of output
under that condition. A smaller candidate can still run. Synthetic
cases cover padding, a balance that fits exactly, loss of space between
tiles, rotation, cancellation, and the nearest position. A foreground
claim transfers before this check. The nearest position keeps its
retained-output allowance. Neither path enlarges the 256 MiB cache.
