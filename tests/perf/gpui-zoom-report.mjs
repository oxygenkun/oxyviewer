// One comparable set of saved GPUI zoom runs. Never pool simulated and window frames.
import { readFileSync } from "node:fs";
import { win32 } from "node:path";
import { metalZoomReport } from "./gpui-metal/report.mjs";
import { decodeBudgets, distribution, memoryPressureEvents, nativeZoomSessions, zoomReadiness, zoomResponses } from "./preview-work.mjs";

const stages = ["input_ms", "response_proxy_ms", "focus_proxy_ms", "viewport_proxy_ms", "leave_ms"];
const clocks = [...stages, "pan_proxy_ms", "fit_proxy_ms", "fit_preview_proxy_ms", "rezoom_proxy_ms"];
const delays = [0, 50, 150, 500];
const navigationIntervals = new Map([["rapid", 80], ["tour", 500]]);
const atlasFields = ["atlas_images", "atlas_textures", "atlas_bytes"];

function elapsedMs(start, end) {
  return Number.isSafeInteger(start) && Number.isSafeInteger(end) && end >= start ? (end - start) / 1000 : null;
}

// The runner maps pan to zoom and tour to rapid before choosing options.
// The separate heif benchmark always runs its own two variants.
export function replayOptions(mode, sharpen = "0") {
  if (mode !== "zoom" && mode !== "rapid") return;
  if (sharpen !== "0" && sharpen !== "1") throw new Error("OXY_GPUI_HIF_SHARPEN must be 0 or 1");
  return { hifSharpen: sharpen === "1" };
}

// A replay advances once per input. The media counter advances only when
// the viewer leaves the current selection. Older builds always reloaded.
export function replaySelections(files, measurements) {
  if (measurements.some(row => "zoom_stall" in row)) return null;
  const steps = measurements.filter(row => "reselect" in row || "leave_ms" in row);
  if (!steps.length) return files.map((_, i) => i + 1);
  if (steps.length !== files.length) return null;
  const ids = [];
  let id = 1;
  for (const [i, row] of steps.entries()) {
    ids.push(id);
    if ("reselect" in row) {
      if (row.reselect !== id || "leave_ms" in row || files[i] !== files[i + 1] ||
          !Number.isFinite(row.after_ms) || row.after_ms < 0) return null;
    } else {
      if (row.selection !== id || !Number.isFinite(row.leave_ms) || row.leave_ms < 0) return null;
      id++;
    }
  }
  return ids;
}

function logRows(lines) {
  return lines.filter(line => /^(selection|reselect|sample|offscreen|offscreen_finished|zoom_scan|zoom_video|zoom_stall|metal_zoom|leases|reads)=/.test(line)
    || /^delivery=\w+ id=full-\d+$/.test(line)).map(line => {
    const row = {};
    const video = line.startsWith("zoom_video=");
    for (const token of line.trim().split(/\s+/)) {
      const pair = /^(\w+)=(\S+)$/.exec(token);
      if (!pair || Object.hasOwn(row, pair[1])) throw new Error("Malformed or duplicate GPUI field");
      if ((video || atlasFields.includes(pair[1]) || ["metal_bytes", "peak_encoded", "trace_us"].includes(pair[1])) &&
          (!/^\d+$/.test(pair[2]) || !Number.isSafeInteger(Number(pair[2])))) {
        throw new Error(`Invalid ${pair[1]} measurement`);
      }
      row[pair[1]] = /^\d+(\.\d+)?$/.test(pair[2]) ? Number(pair[2]) : pair[2];
    }
    return row;
  });
}

// Video observations and the scan share an origin. The viewport and leave
// clocks are selection-relative, so only their log order can bracket playback.
function scanVideo(rows, zoom) {
  const videos = rows.filter(row => "zoom_video" in row);
  if (!videos.length) return;
  const [video] = videos;
  const { opened_us: opened, first_us: first, seek_us: seek, advanced_us: advanced,
    closed_us: closed, position_ms: positionMs } = video;
  const times = [opened, first, seek, advanced, closed, zoom];
  const at = rows.indexOf(video);
  const viewport = rows.findIndex(row => row.selection === 1 && "viewport_proxy_ms" in row);
  const leave = rows.findIndex(row => row.selection === 1 && "leave_ms" in row);
  // The offscreen footer also counts repeated clicks without another zoom.
  const resumed = rows.some(row => row.selection === 2 && "viewport_proxy_ms" in row);
  if (videos.length !== 1 || video.zoom_video !== 1 || Object.keys(video).length !== 7 ||
      !resumed || viewport < 0 || at <= viewport || at >= leave ||
      !Number.isSafeInteger(positionMs) || positionMs <= 2500 ||
      times.some((us, i) => !Number.isSafeInteger(us) || us < 0 || (i && us < times[i - 1]))) {
    throw new Error("Invalid GPUI offscreen scan video");
  }
  // First means observed dimensions, advance means position past the seek.
  return { openedMs: opened / 1000, firstMs: first / 1000, seekMs: seek / 1000,
    advancedMs: advanced / 1000, closedMs: closed / 1000, positionMs,
    openToFirstMs: elapsedMs(opened, first), seekToAdvanceMs: elapsedMs(seek, advanced),
    openToCloseMs: elapsedMs(opened, closed) };
}

// The copy step runs before the first selection in both arms. Keep time
// spent draining the index and tag scan out of the foreground frame gaps.
function scanSummary(rows, count) {
  const reports = rows.filter(row => "zoom_scan" in row);
  const [summary] = reports;
  const video = scanVideo(rows, summary?.zoom_us);
  if (!summary) return;
  const { zoom_scan: mode, files, repeats = 1, embedded_at_exit: embeddedAtExit, zoom_us: zoom, directories_us: directories,
    index_us: index, embedded_us: embedded, tags_us: tags } = summary;
  const withTags = mode === "scan";
  const indexing = withTags || mode === "index";
  // Earlier captures always staged one file per input and only reported
  // completion. An absent progress count cannot be interpreted as zero.
  const extended = "repeats" in summary;
  let storage;
  if ("scan_parent" in summary || "profile_volume" in summary || "scan_volumes" in summary) {
    const { scan_parent: parent, profile_volume: profileVolume, scan_volumes: volumes } = summary;
    const relation = { s: "shared", d: "separate", u: "unknown" };
    // Repeated copies increase the scan size, not the foreground input count.
    if (!extended || !["profile", "custom"].includes(parent) || !Object.values(relation).includes(profileVolume) ||
        typeof volumes !== "string" || volumes.length !== count || !/^[sdu]+$/.test(volumes)) {
      throw new Error("Invalid GPUI offscreen scan storage");
    }
    storage = { parent, profileVolume, foregroundVolumes: Array.from(volumes, code => relation[code]) };
  }
  // Older scans observed Core events but never ran the two window receivers.
  // Missing counts and an active receiver with no work are different workloads.
  let uiAtZoomEnd;
  if (Object.keys(summary).some(key => key.startsWith("ui_"))) {
    const { ui_selected: selected, ui_batches: batches, ui_marks: marks, ui_tags: tags } = summary;
    if (!storage || [selected, batches, marks, tags].some(n => !Number.isSafeInteger(n) || n < 0) ||
        (!batches && (marks || tags))) {
      throw new Error("Invalid GPUI offscreen scan delivery");
    }
    uiAtZoomEnd = { selected, batches, marks, tags };
  }
  const extra = (extended ? (withTags ? 2 : 1) : 0) + (storage ? 3 : 0) + (uiAtZoomEnd ? 4 : 0);
  const times = indexing ? [zoom, directories, index] : [zoom];
  if (withTags) times.push(embedded, tags);
  if (reports.length !== 1 || summary !== rows.at(-2) || !Number.isSafeInteger(files) || files !== count * repeats ||
      !Number.isSafeInteger(repeats) || repeats < 1 || repeats > 1024 ||
      (mode === "index" && !extended) ||
      (withTags && extended && (!Number.isSafeInteger(embeddedAtExit) || embeddedAtExit < 0 || embeddedAtExit > files)) ||
      (!indexing && mode !== "control") || Object.keys(summary).length !== times.length + 2 + extra ||
      times.some(time => !Number.isSafeInteger(time) || time < 0) ||
      (indexing && index < directories) || (withTags && tags < embedded)) {
    throw new Error("Invalid GPUI offscreen scan summary");
  }
  const frames = rows.filter(row => "offscreen" in row);
  const gaps = frames.slice(1).map((row, i) => elapsedMs(frames[i].trace_us, row.trace_us));
  const timed = gaps.length > 0 && gaps.every(Number.isFinite);
  return { mode, files, repeats, zoomMs: zoom / 1000,
    ...(storage && { storage }),
    ...(uiAtZoomEnd && { uiAtZoomEnd }),
    ...(video && { video }),
    ...(extended && withTags && { embeddedAtExit }),
    ...(indexing && { directoriesMs: directories / 1000, indexMs: index / 1000 }),
    ...(withTags && { embeddedMs: embedded / 1000, tagsMs: tags / 1000 }),
    ...(indexing && { drainMs: (Math.max(index, tags ?? 0, zoom) - zoom) / 1000 }),
    frameIntervalsMs: timed ? distribution(gaps) : null,
    intervalsOver50Ms: timed ? gaps.filter(ms => ms > 50).length : null };
}

// Direct --perf-zoom captures have a completion count but no file manifest.
// Require a single drained window session, including the Core shutdown result.
function windowLogCount(lines, run) {
  const markers = lines.filter(line => /^(?:leases=|smoke complete:|core stopped|offscreen[=_])/.test(line) ||
    /^(?:Preview failed:|Core shutdown timed out|preview_trace event=shutdown_timeout)/.test(line));
  const count = /^smoke complete: ([1-9]\d*) previews$/.exec(markers[1])?.[1];
  if (markers.length !== 3 || !markers[0].startsWith("leases=") || !count || markers[2] !== "core stopped") {
    throw new Error(`Run ${run}: incomplete or mixed GPUI window log`);
  }
  return Number(count);
}

// A worker holds its source through the last send. Prepared frames move
// into the UI, so their original capacity would count merged tiles twice.
function liveSource(row, pair) {
  const buffer = pair?.storage;
  if (!buffer || buffer.storage === "Tiles") return null;
  const { Selected, FullPixelsReady, FullTilesSent, SelectionEnded } = pair;
  if (![Selected, FullPixelsReady, FullTilesSent, SelectionEnded].every(Number.isSafeInteger)) return null;
  // The events and sample use a truncated microsecond clock. Ties at
  // either boundary cannot establish that the worker held these pixels.
  return Selected <= FullPixelsReady && FullPixelsReady < row.trace_us &&
    row.trace_us < FullTilesSent && row.trace_us < SelectionEnded ? buffer : null;
}

function artifactInputStage(pair) {
  const starts = ["FullReadStarted", "FullValidationStarted"].filter(key => key in pair);
  return starts.length === 1 ? starts[0] : null;
}

// Overlapping buffers require strictly ordered timestamps. For timing
// alone two successive stages can land in the same microsecond.
function orderedArtifact(pair, { allowTies = false } = {}) {
  const start = artifactInputStage(pair);
  if (!start || pair.regions || "PageSourceReady" in pair || "PageSourceMerged" in pair) return false;
  const times = [pair.Selected, pair.full, pair[start], pair.FullBytesReady,
    ...("FullDecodeStarted" in pair ? [pair.FullDecodeStarted] : []), pair.FullPixelsReady, pair.SelectionEnded];
  return times.every((us, i) => Number.isSafeInteger(us) &&
    (!i || (allowTies ? times[i - 1] <= us : times[i - 1] < us)));
}

// Full records both capacities before dropping its input. During the
// preceding interval only the compressed buffer is known to be live.
function selectedInputs(measurements, requests) {
  const live = new Map();
  let count = 0;
  let peak = null;
  for (const { selection, leave_ms } of measurements) {
    if (leave_ms === undefined) continue;
    const pair = requests.get(String(selection));
    if (!pair?.storage || !orderedArtifact(pair)) continue;
    live.set(selection, pair);
    // Prepared tiles move out of the warm cache. Keep them out of the
    // input + decoded source handoff, even if we observed their input.
    const { storage, inputBytes, pixelBytes: sourceBytes } = pair.storage;
    if (storage === "Tiles") continue;
    const total = inputBytes + sourceBytes;
    if (!Number.isSafeInteger(total)) throw new Error("Invalid input handoff bytes");
    if (!peak || total > peak.total) peak = { selection, storage, inputBytes, sourceBytes, total };
    count++;
  }
  return { live, handoff: peak && { count, peak } };
}

// At the last send, all copied tiles are in the channel or the viewer,
// and the worker still owns the source. A successful merge lets a later
// frame establish their size even if no frame observed the worker.
function deliveryBytes(mergedTiles, requests) {
  let count = 0;
  let peak = null;
  for (const [selection, tiles] of mergedTiles) {
    const pair = requests.get(String(selection));
    // A native HEIF or ambiguous Full request has a null request time.
    if (!tiles || !pair.storage || pair.storage.storage === "Tiles" || pair.full === null ||
        pair.regions || "PageSourceReady" in pair || "PageSourceMerged" in pair) continue;
    const times = [pair.Selected, pair.FullPixelsReady, pair.FullTilesSent, pair.FullMerged, pair.SelectionEnded];
    if (!times.every((us, i) => Number.isSafeInteger(us) && (!i || times[i - 1] <= us))) continue;
    const { storage, pixelBytes: sourceBytes } = pair.storage;
    const total = sourceBytes + tiles;
    if (!Number.isSafeInteger(total)) throw new Error("Invalid delivery bytes");
    if (!peak || total > peak.total) peak = { selection, storage, sourceBytes, tiles, total };
    count++;
  }
  return peak ? { count, peak } : null;
}

// The headless probe deduplicates image IDs within each frame. Never add
// independent maxima, and keep these logical sizes separate from process RSS.
function retainedBytes(measurements, requests) {
  const visible = ["grid", "photo", "tiles", "interim"];
  const owners = ["recent", "neighbors", ...visible];
  const maxima = Object.fromEntries(owners.map(key => [key, null]));
  let peak = null;
  let warmPeak = null;
  let atlasPeak = null;
  let completeAtlas = true;
  let metalPeak = null;
  let completeMetal = true;
  let frames = 0;
  let warmBusyFrames = 0;
  let timed = 0;
  const inputs = selectedInputs(measurements, requests);
  let inputOverlapPeak = null;
  let sourceOverlapPeak = null;
  const mergedTiles = new Map();
  for (const row of measurements) {
    if (!("offscreen" in row)) continue;
    const busy = "warm_busy" in row;
    if (busy && (row.warm_busy !== "true" || "recent" in row || "neighbors" in row)) {
      throw new Error("Invalid warm_busy sample");
    }
    // Earlier captures omitted some owners. A partial sum would be misleading.
    const available = busy ? visible : owners;
    if (available.some(key => !(key in row))) return null;
    let total = busy ? null : 0;
    for (const key of available) {
      const bytes = row[key];
      if (!Number.isSafeInteger(bytes) || bytes < 0) throw new Error("Invalid retained bytes");
      maxima[key] = Math.max(maxima[key] ?? 0, bytes);
      if (!busy) total += bytes;
    }
    // The device counters and visible images remain available when
    // try_lock misses. There is no simultaneous logical sum for that frame.
    completeAtlas &&= atlasFields.every(key => key in row);
    if (completeAtlas && (!atlasPeak || row.atlas_bytes > atlasPeak.bytes)) {
      atlasPeak = { selection: row.offscreen, images: row.atlas_images, textures: row.atlas_textures,
        bytes: row.atlas_bytes, logicalBytes: total };
    }
    completeMetal &&= "metal_bytes" in row;
    if (completeMetal && (!metalPeak || row.metal_bytes > metalPeak.bytes)) {
      metalPeak = { selection: row.offscreen, bytes: row.metal_bytes, logicalBytes: total,
        atlasBytes: atlasFields.every(key => key in row) ? row.atlas_bytes : null };
    }
    const pair = requests.get(String(row.offscreen));
    if (pair && pair.FullMerged < row.trace_us && row.trace_us < pair.SelectionEnded) {
      // A changing or empty total after merge invalidates this selection,
      // including observations made while the warm cache is busy.
      const prior = mergedTiles.get(row.offscreen) ?? row.tiles;
      mergedTiles.set(row.offscreen, prior === row.tiles ? row.tiles : 0);
    }
    if (busy) {
      warmBusyFrames++;
      continue;
    }
    if (!Number.isSafeInteger(total)) throw new Error("Invalid retained bytes");
    frames++;
    if (!peak || total > peak.total) {
      peak = { selection: row.offscreen, total, ...Object.fromEntries(owners.map(key => [key, row[key]])) };
    }
    if ("trace_us" in row) {
      timed++;
      const input = inputs.live.get(row.offscreen);
      if (input && input.FullBytesReady < row.trace_us && row.trace_us < input.FullPixelsReady) {
        const { inputBytes } = input.storage;
        const combined = total + inputBytes;
        if (!Number.isSafeInteger(combined)) throw new Error("Invalid input overlap bytes");
        if (!inputOverlapPeak || combined > inputOverlapPeak.total) {
          inputOverlapPeak = { selection: row.offscreen, traceUs: row.trace_us, inputBytes,
            logicalBytes: total, total: combined };
        }
      }
      const source = liveSource(row, pair);
      if (source && (!sourceOverlapPeak || total + source.pixelBytes > sourceOverlapPeak.total)) {
        const combined = total + source.pixelBytes;
        if (!Number.isSafeInteger(combined)) throw new Error("Invalid source overlap bytes");
        sourceOverlapPeak = { selection: row.offscreen, traceUs: row.trace_us, storage: source.storage,
          sourceBytes: source.pixelBytes, logicalBytes: total, tiles: row.tiles, total: combined };
      }
    }
    // Warm samples both owners under one lock. Their combined usage can
    // peak in a different frame from either owner or all retained pixels.
    const { recent, neighbors } = row;
    if (!warmPeak || recent + neighbors > warmPeak.total) {
      warmPeak = { selection: row.offscreen, recent, neighbors, total: recent + neighbors };
    }
  }
  if (!peak && !warmBusyFrames) return null;
  return { frames, ...(warmBusyFrames && { warmBusyFrames }), maxima, peak, warmPeak,
    ...(inputs.live.size && { inputOverlapPeak: timed === frames ? inputOverlapPeak : null }),
    ...(inputs.handoff && { inputHandoff: inputs.handoff }),
    ...(timed > 0 && { sourceOverlapPeak: timed === frames ? sourceOverlapPeak : null }),
    delivery: timed === frames ? deliveryBytes(mergedTiles, requests) : null,
    atlasPeak: completeAtlas ? atlasPeak : null,
    metalPeak: completeMetal ? metalPeak : null };
}

function logResources(text, measurements, requests) {
  // Match macOS /usr/bin/time -l only. GNU time reports RSS in KiB.
  const rss = /^\s*(\d+)\s+maximum resident set size\s*$/m.exec(text);
  const footprint = /^\s*(\d+)\s+peak memory footprint\s*$/m.exec(text);
  const cpu = /^\s*([\d.]+) real\s+([\d.]+) user\s+([\d.]+) sys\s*$/m.exec(text);
  return {
    peakRssBytes: rss ? Number(rss[1]) : null,
    ...(footprint && { peakFootprintBytes: Number(footprint[1]) }),
    seconds: cpu ? { wall: +cpu[1], user: +cpu[2], kernel: +cpu[3] } : null,
    retainedBytes: retainedBytes(measurements, requests),
  };
}

const regionStages = ["Requested", "Started", "Decoded", "Prepared", "Merged"];
const regionMetrics = ["inputToRegionRequestMs", "regionQueueMs", "regionDecodeMs",
  "regionTileMs", "regionMergeMs", "regionToFocusMs"];
const viewActions = ["actual", "panOut", "panBack", "fit", "rezoom"];

function regionPhases(row, from, to) {
  if (!row || "Failed" in row || "Cancelled" in row) return null;
  const times = [from, ...regionStages.map(stage => row[stage]), to];
  if (!times.every((us, i) => Number.isSafeInteger(us) && (!i || times[i - 1] <= us))) return null;
  return Object.fromEntries(regionMetrics.slice(1, -1).map((metric, i) =>
    [metric, elapsedMs(times[i + 1], times[i + 2])]));
}

// An abandoned page has no covering view. Keep it on its selection even
// when the worker observes cancellation after the next selection begins.
function cancelledRegions(pair) {
  const cancelled = [];
  for (const [revision, row] of pair.regions ?? []) {
    if (!("Cancelled" in row) || "Merged" in row || "Failed" in row) continue;
    if ("SelectionEnded" in pair && elapsedMs(row.Requested, pair.SelectionEnded) === null) continue;
    // A queued replacement has only Requested and Cancelled. Otherwise
    // require an unambiguous prefix of the worker's normal stages.
    const last = regionStages.findLastIndex(key => key in row);
    const times = [pair.Selected, ...regionStages.slice(0, last + 1).map(key => row[key]), row.Cancelled];
    if (last < 0 || !times.every((us, i) => Number.isSafeInteger(us) && (!i || times[i - 1] <= us))) continue;
    const at = us => elapsedMs(pair.Selected, us);
    cancelled.push({ revision, requestedAtMs: at(row.Requested), startedAtMs: at(row.Started),
      ...("Decoded" in row && { decodedAtMs: at(row.Decoded) }),
      ...("Prepared" in row && { preparedAtMs: at(row.Prepared) }),
      cancelledAtMs: at(row.Cancelled) });
  }
  return cancelled.sort((a, b) => a.revision - b.revision);
}

// Older traces only identify a page if exactly one revision merged
// between input and focus. Never use that fallback for explicit views.
function firstRegion(pair) {
  let row;
  if (pair.views) {
    const actual = pair.viewEvents.get(1);
    const page = pair.regions?.get(pair.views.find(v => v.view === 1)?.region?.revision);
    if (page && pair.ZoomInput <= actual.Input && actual.Input <= page.Requested &&
        pair.FocusProxy <= actual.Covered) row = page;
  } else {
    const merged = [...(pair.regions?.values() ?? [])].filter(page =>
      "Merged" in page && (!Number.isSafeInteger(page.Merged) ||
        (pair.ZoomInput <= page.Merged && page.Merged <= pair.FocusProxy)));
    if (merged.length === 1) row = merged[0];
  }
  const phases = regionPhases(row, pair.ZoomInput, pair.FocusProxy);
  return phases ? { inputToRegionRequestMs: elapsedMs(pair.ZoomInput, row.Requested), ...phases,
    regionToFocusMs: elapsedMs(row.Merged, pair.FocusProxy) }
    : Object.fromEntries(regionMetrics.map(metric => [metric, null]));
}

// A state-only callback in an old window can precede layout, even when a
// layer was built later in the same display interval. Keep its measured time.
function layerOrder(input, layer, covered, ended, elapsed) {
  if (elapsed === null) return "invalid";
  if (layer === undefined) return "missing";
  if (elapsedMs(input, layer) === null || layer > ended) return "invalid";
  return layer <= covered ? "ordered" : "earlyCallback";
}

function viewTimeline(pair, tracksLayers, readyAtInput) {
  const views = [];
  const events = [...pair.viewEvents].sort(([a], [b]) => a - b);
  for (const [view, { Input, FocusMerged, FocusLayer, TargetLayer, Covered, revision }] of events) {
    const inputAtMs = elapsedMs(pair.Selected, Input);
    if (inputAtMs === null || Input > pair.SelectionEnded) continue;
    // The replay waits for coverage before issuing the next command.
    const overlaps = events.some(([other, row]) =>
      (other < view && row.Covered > Input) ||
      (other > view && Number.isSafeInteger(row.Input) && Covered > row.Input));
    const elapsed = overlaps || Covered > pair.SelectionEnded ? null : elapsedMs(Input, Covered);
    // This is the first constructed layer covering the requested viewport.
    // The selection's first visible tile may belong to an earlier step.
    const order = layerOrder(Input, TargetLayer, Covered, pair.SelectionEnded, elapsed);
    const targetLayerAtMs = order === "ordered" ? elapsedMs(pair.Selected, TargetLayer) : null;
    // Only Actual has a focus callback. It can precede the viewport layer.
    const hasProxy = view === 1 && elapsedMs(Input, pair.FocusProxy) !== null && pair.FocusProxy <= Covered;
    const focusLayerAtMs = view !== 4 && order === "ordered" && elapsedMs(Input, FocusLayer) !== null &&
      FocusLayer <= TargetLayer && (!hasProxy || FocusLayer <= pair.FocusProxy)
      ? elapsedMs(pair.Selected, FocusLayer) : null;
    // Only a new, non-paged Actual tile can complete the focus after input.
    const focusMergedAtMs = view === 1 && !readyAtInput && revision === null && !("OriginalAsFull" in pair) &&
      focusLayerAtMs !== null && elapsedMs(Input, FocusMerged) !== null && FocusMerged <= FocusLayer
      ? elapsedMs(pair.Selected, FocusMerged) : null;
    const page = pair.regions?.get(revision);
    const phases = elapsed === null ? null : regionPhases(page, pair.Selected, Covered);
    // A surviving page may cover a return pan without another decode.
    const region = phases ? { revision, requestedAtMs: elapsedMs(pair.Selected, page.Requested),
      mergedAtMs: elapsedMs(pair.Selected, page.Merged), ...(page.Requested >= Input && phases) } : null;
    views.push({ view, action: viewActions[view - 1], inputAtMs,
      ...(tracksLayers && { layerOrder: order }),
      ...(FocusMerged !== undefined && { focusMergedAtMs }),
      ...(FocusLayer !== undefined && { focusLayerAtMs }),
      ...(TargetLayer !== undefined && { targetLayerAtMs }),
      coveredAtMs: elapsed === null ? null : elapsedMs(pair.Selected, Covered), elapsedMs: elapsed, region });
  }
  return views;
}

const pixelStages = ["FullReadStarted", "FullValidationStarted", "FullBytesReady", "FullDecodeStarted", "FullPixelsReady"];
const tileStages = ["FirstTileSent", "CenteredFocusSent", "CenteredViewportSent", "FullTilesSent"];
const artifactStages = [...pixelStages, ...tileStages];
const jpegFitStages = ["BaseJpegDecodeStarted", "BaseJpegDecoded", "BaseJpegResized", "BaseJpegOriented", "BaseJpegColorReady"];
const baseStages = ["Selected", "BaseReadStarted", "BaseBytesReady", ...jpegFitStages, "BaseReady", "SelectionEnded"];
const plainStage = /^preview_trace us=\d+ event=loupe_stage id=full-\d+ stage=\w+$/;

// Capacity is sampled once, while the input and returned pixels coexist.
// A prepared tile is moved into the viewer, so never add its bytes twice.
function artifactStorage(line) {
  const match = / stage=FullPixelsReady storage=(Rgb|Rgba|Transposed|Tiles) input_bytes=([1-9]\d*) pixel_bytes=([1-9]\d*)$/.exec(line);
  if (!match || ![+match[2], +match[3]].every(Number.isSafeInteger)) return null;
  return { storage: match[1], inputBytes: +match[2], pixelBytes: +match[3] };
}

function completeTrace(trace) {
  if (!Array.isArray(trace) || trace.some(line => typeof line !== "string")) return false;
  const footers = trace.filter(line => line.startsWith("preview_trace dropped="));
  return footers.length === 1 && footers[0] === "preview_trace dropped=0";
}

// Join only by the selection ID local to this process. Core admission
// is independent of GPUI reusing decoded preview pixels.
function loupeRequests(trace, measurements) {
  const requests = new Map();
  if (!completeTrace(trace)) return requests;
  // Earlier captures did not instrument layers. Only label a missing marker
  // if this process advertised the new proxy or observed a layer elsewhere.
  let tracksLayers = measurements.some(row => row.proxy === "layer");
  // HEIF uses the same session events. Only the host's delivery marker
  // identifies a strip reader, including in logs without a file manifest.
  const deliveries = measurements.filter(row => row.delivery && /^full-\d+$/.test(row.id));
  for (const [id, rows] of Map.groupBy(deliveries, row => row.id.slice(5))) {
    if (rows.some(row => row.delivery === "tiff_strip")) requests.set(id, { strip: rows.length === 1 ? {} : null });
  }
  for (const line of trace) {
    if (!line.startsWith("preview_trace ")) continue;
    // Count requests before Core decides to hit, join or start a producer.
    // A single selection may issue several ranks and generations.
    if (line.includes(" event=request id=neighbor-")) {
      const [, id, key] = / id=neighbor-(\d+)-(\d+-\d+)(?: |$)/.exec(line) ?? [];
      if (!id) continue;
      const pair = requests.get(id) ?? {};
      pair.neighborRequests ??= new Map();
      const [, stamp, epoch] = /^preview_trace us=(\d+) event=request id=neighbor-\d+-\d+-\d+ level=Full priority=Preload(?: epoch=Some\((\d+)\))?$/.exec(line) ?? [];
      const valid = stamp && (!epoch || epoch === id) && !pair.neighborRequests.has(key);
      pair.neighborRequests.set(key, valid ? Number(stamp) : null);
      requests.set(id, pair);
      continue;
    }
    const [, kind, id] = / id=(loupe|full)-(\d+)(?: |$)/.exec(line) ?? [];
    if (!id) continue;
    const event = / event=(\w+)(?: |$)/.exec(line)?.[1];
    const pair = requests.get(id) ?? {};
    if (kind === "full" && pair.strip) {
      if (event?.startsWith("heif_") || ["enqueue", "hit", "join_active", "join_pending"].includes(event)) {
        pair.strip = null;
      } else if (["request", "session_enqueue", "session_start", "session_end"].includes(event)) {
        const [, us, details = ""] = /^preview_trace us=(\d+) event=\w+ id=full-\d+(?: (.*))?$/.exec(line) ?? [];
        if (!us || event in pair.strip) pair.strip = null;
        else pair.strip[event] = { us: Number(us), details };
      }
    }
    if (kind === "full" && event === "loupe_stage") {
      const stage = / stage=(\w+)(?: |$)/.exec(line)?.[1];
      if (pair.strip && (stage === "Selected" || tileStages.includes(stage)) && !plainStage.test(line)) pair.strip = null;
      const base = baseStages.includes(stage);
      if (base && !plainStage.test(line)) pair.invalidJpegFit = true;
      const layer = /^First(Photo|Thumbnail|Interim|Full)Layer$/.exec(stage)?.[1];
      if (!base && !layer && !artifactStages.includes(stage) &&
        !["ZoomInput", "ResponseProxy", "FocusProxy", "ViewportProxy", "FirstTileMerged", "FirstZoomTileLayer",
        "FullMerged", "OriginalAsFull", "FullWorkerEnded", "PageSourceReady", "PageSourceMerged"].includes(stage)) continue;
      // These layers are mutually exclusive. Even two different types
      // invalidate the sample, regardless of the order of the trace lines.
      const key = layer ? "FirstLayer" : stage;
      pair[key] = key in pair ? null : Number(/ us=(\d+)(?: |$)/.exec(line)?.[1]);
      if (layer) pair.firstLayer = layer.toLowerCase();
      if (stage === "FullPixelsReady") pair.storage = artifactStorage(line);
      if (pixelStages.includes(stage) && !plainStage.test(line) &&
          !(stage === "FullPixelsReady" && pair.storage)) pair.invalidArtifact = true;
    } else if (kind === "full" && event === "loupe_tile_queue") {
      pair.queueLine = "queueLine" in pair ? null : line;
    } else if (kind === "full" && event === "loupe_view") {
      pair.viewEvents ??= new Map();
      const [, us, index, stage, token] =
        /^preview_trace us=(\S+) event=loupe_view id=full-\d+ view=([1-5]) stage=(Input|FocusMerged|FocusLayer|TargetLayer|Covered) region=(.*)$/.exec(line) ?? [];
      if (stage) {
        if (stage === "TargetLayer") tracksLayers = true;
        const view = Number(index), row = pair.viewEvents.get(view) ?? {};
        const revision = /^[1-9]\d*$/.test(token) ? Number(token) : null;
        const valid = token === "none" || (stage === "Covered" && view !== 4 && Number.isSafeInteger(revision));
        row[stage] = stage in row || !valid || !/^\d+$/.test(us) ? null : Number(us);
        if (stage === "Covered") row.revision = revision;
        pair.viewEvents.set(view, row);
      }
    } else if (kind === "full" && event === "loupe_region") {
      const revision = Number(/ revision=(\d+)(?: |$)/.exec(line)?.[1]);
      const stage = / stage=(\w+)(?: |$)/.exec(line)?.[1];
      if (!Number.isSafeInteger(revision) || revision < 1 ||
          !(regionStages.includes(stage) || stage === "Cancelled" || stage === "Failed")) continue;
      pair.regions ??= new Map();
      const row = pair.regions.get(revision) ?? {};
      row[stage] = stage in row ? null : Number(/ us=(\d+)(?: |$)/.exec(line)?.[1]);
      pair.regions.set(revision, row);
    } else if (event === "request" || event === "heif_request") {
      // A HEIF fallback can submit a second request with the same ID.
      const us = Number(/ us=(\d+)(?: |$)/.exec(line)?.[1]);
      if (kind === "full") pair.heif = !(kind in pair) && event === "heif_request" ? us : null;
      pair[kind] = kind in pair || event !== "request" ? null : us;
    } else if (["enqueue", "hit", "join_active", "join_pending"].includes(event)) {
      const us = Number(/ us=(\d+)(?: |$)/.exec(line)?.[1]);
      const field = kind + "Outcome";
      pair[field] = field in pair || elapsedMs(pair[kind], us) === null ? "unknown" : event;
    }
    requests.set(id, pair);
  }
  const ready = new Set(measurements.filter(row => row.focus_ready === "true" || row.full_ready === "true")
    .map(row => String(row.selection)));
  for (const [id, pair] of requests) {
    if (pair.viewEvents) pair.views = viewTimeline(pair, tracksLayers, ready.has(id));
  }
  return requests;
}

// A small original can supply Full without a separate worker. BaseReady on
// its own does not establish this. Keep missing and ambiguous samples visible.
function neighborOrder(pair) {
  const stamps = [...pair.neighborRequests.values()];
  const ready = ["FullMerged", "OriginalAsFull"].filter(stage => stage in pair);
  const stage = ready.length === 1 && elapsedMs(pair.Selected, pair[ready[0]]) !== null ? ready[0] : null;
  const valid = stamps.every(us => elapsedMs(pair.Selected, us) !== null);
  const first = valid ? Math.min(...stamps) : null;
  return {
    requests: stamps.length,
    stage,
    firstRequestMs: elapsedMs(pair.Selected, first),
    firstRequestMinusReadyUs: stage && valid ? first - pair[stage] : null,
  };
}

// A request-order audit can also use traces without a completed zoom.
export function gpuiNeighborOrder(trace) {
  if (!completeTrace(trace)) return null;
  const audit = [];
  for (const [selection, pair] of loupeRequests(trace, [])) {
    if (pair.neighborRequests) audit.push({ selection: Number(selection), ...neighborOrder(pair) });
  }
  return audit;
}

// The queue payload after a send and the capacities held before attempting
// a send are separate peaks. A second stream on the same ID is ambiguous.
function observedTileQueue(pair) {
  if (!pair.queueLine) return;
  const fields = /^preview_trace us=(\d+) event=loupe_tile_queue id=full-\d+ slots=(6|24) sent=(\d+) peak_bytes=(\d+) tiles_at_peak=(\d+) last_bytes=(\d+) last_tiles=(\d+)(?: queued_capacity=(\d+) queued_tiles=(\d+) worker_capacity=(\d+))?$/.exec(pair.queueLine);
  if (!fields) return;
  const values = fields.slice(1).filter(value => value !== undefined).map(Number);
  if (!values.every(Number.isSafeInteger)) return;
  const [us, slots, sent, peakBytes, tilesAtPeak, lastBytes, lastTiles,
    queuedCapacity, queuedTiles, workerCapacity] = values;
  if (elapsedMs(pair.Selected, us) === null ||
      ("FullWorkerEnded" in pair && elapsedMs(us, pair.FullWorkerEnded) === null)) return;
  const tileBytes = (slots === 6 ? 1024 : 512) ** 2 * 4;
  const fits = (bytes, tiles) => tiles <= Math.min(slots, sent) &&
    bytes % 4 === 0 && bytes >= 4 * tiles && bytes <= tileBytes * tiles;
  if (lastBytes > peakBytes || !fits(peakBytes, tilesAtPeak) || !fits(lastBytes, lastTiles)) return;
  const queue = { slots, sent, peakBytes, tilesAtPeak, lastBytes, lastTiles };
  if (workerCapacity === undefined) return sent ? { us, queue } : undefined;
  const totalCapacity = queuedCapacity + workerCapacity;
  if (!Number.isSafeInteger(totalCapacity) || totalCapacity < peakBytes || workerCapacity < 4 ||
      queuedTiles > Math.min(slots, sent) || queuedCapacity < queuedTiles * 4 ||
      (!queuedTiles && queuedCapacity)) return;
  queue.beforeSend = { queuedCapacity, queuedTiles, workerCapacity, totalCapacity };
  return { us, queue };
}

// On success the queue summary follows the last tile send and receipt of
// Complete. It precedes sending Finished. The store notice can race both
// the summary and the UI merge, so preserve the sign of that difference.
function heifTileHandoff(pair, completion, summary) {
  if (!completion || !summary?.queue.sent || !Number.isSafeInteger(pair.FullMerged)) return;
  const { completeUs, noticeUs } = completion;
  if (summary.us < completeUs || summary.us > pair.FullMerged ||
      ("SelectionEnded" in pair && elapsedMs(pair.FullMerged, pair.SelectionEnded) === null)) return;
  return {
    completeToStoreNoticeUs: noticeUs - completeUs,
    queueSummaryMinusStoreNoticeUs: summary.us - noticeUs,
    queueSummaryToMergeUs: pair.FullMerged - summary.us,
  };
}

// The producer can stop after the focus group. These timestamps describe
// the original target only, independently of any subsequent pan or zoom.
function centeredDelivery(pair, at, start = "FullPixelsReady") {
  if (!("CenteredFocusSent" in pair || "CenteredViewportSent" in pair)) return undefined;
  const order = [start, "FirstTileSent", "CenteredFocusSent"];
  if ("CenteredViewportSent" in pair || "FullTilesSent" in pair) order.push("CenteredViewportSent");
  if ("FullTilesSent" in pair) order.push("FullTilesSent");
  const times = order.map(at);
  if (times.some((ms, i) => ms === null || (i > 0 && ms < times[i - 1]))) return null;
  return { focusSentAtMs: at("CenteredFocusSent"), viewportSentAtMs: at("CenteredViewportSent") };
}

// The strip worker produces each tile on demand. There is no whole-image
// pixel handoff or encoded input buffer to attribute to this session.
function tiffStripDelivery(pair, at) {
  const { strip, Selected, full } = pair;
  if (!strip || pixelStages.some(key => key in pair) || pair.regions || "PageSourceReady" in pair ||
      "PageSourceMerged" in pair || ("SelectionEnded" in pair && elapsedMs(full, pair.SelectionEnded) === null)) return;
  const { request, session_enqueue: enqueue, session_start: start, session_end: end } = strip;
  if (!request || !enqueue || !start || !end ||
      !/^level=Full priority=Loupe(?: epoch=Some\(\d+\))?$/.test(request.details) ||
      !/^(?:slots=[1-9]\d*)?$/.test(start.details)) return;
  // queued_us is captured under the queue lock. The enqueue row itself
  // can appear after session_start once the worker has acquired the lock.
  const queued = Number(/^queued_us=(\d+)$/.exec(enqueue.details)?.[1]);
  const sent = [...tileStages, "FullWorkerEnded"].filter(key => key in pair);
  const times = [Selected, full, queued, start.us, ...sent.map(key => pair[key]), end.us];
  if (!times.every((us, i) => Number.isSafeInteger(us) && (!i || times[i - 1] <= us)) ||
      elapsedMs(queued, enqueue.us) === null) return;
  // Core samples the tail just before recording the session_end timestamp.
  const cancel = /^cancelled=true tail_us=Some\((\d+)\) cancelled_us=Some\((\d+)\)$/.exec(end.details);
  const tailUs = cancel ? Number(cancel[1]) : null;
  const cancelledUs = cancel ? Number(cancel[2]) : null;
  if (cancel) {
    if (!Number.isSafeInteger(tailUs) || !Number.isSafeInteger(cancelledUs) ||
        cancelledUs < start.us || tailUs > end.us - cancelledUs) return;
  } else if (end.details !== "cancelled=false tail_us=None cancelled_us=None" || !("FullTilesSent" in pair)) return;
  if (("FullTilesSent" in pair || "FirstTileMerged" in pair) && !("FirstTileSent" in pair)) return;
  const centered = centeredDelivery(pair, at, "full");
  if (centered === null) return;
  return {
    atMs: at("full"), queuedAtMs: elapsedMs(Selected, queued), startAtMs: elapsedMs(Selected, start.us),
    endAtMs: elapsedMs(Selected, end.us), admissionMs: elapsedMs(full, queued),
    queueMs: elapsedMs(queued, start.us), workerMs: elapsedMs(start.us, end.us),
    cancelled: cancel !== null, requestToCancelMs: elapsedMs(full, cancelledUs),
    cancelToEndMs: elapsedMs(cancelledUs, end.us), tailUs,
    firstTileSentAtMs: at("FirstTileSent"), firstTileHandoffMs: elapsedMs(pair.FirstTileSent, pair.FirstTileMerged),
    ...(centered && { centered }),
    allTilesSentAtMs: at("FullTilesSent"), finalHandoffMs: elapsedMs(pair.FullTilesSent, pair.FullMerged),
  };
}

// Only a complete Fit conversion identifies these phases. The read and UI
// handoffs may be absent, but must bracket the same conversion if recorded.
function jpegFitDelivery(pair) {
  if (pair.invalidJpegFit || !jpegFitStages.every(key => key in pair)) return;
  const times = baseStages.filter(key => key in pair).map(key => pair[key]);
  if (!times.every((us, i) => Number.isSafeInteger(us) && (!i || times[i - 1] <= us))) return;
  const [start, decoded, resized, oriented, color] = jpegFitStages.map(key => pair[key]);
  return {
    bytesToDecodeMs: elapsedMs(pair.BaseBytesReady, start), decodeMs: elapsedMs(start, decoded),
    resizeMs: elapsedMs(decoded, resized), orientationRgbaMs: elapsedMs(resized, oriented),
    colorMs: elapsedMs(oriented, color), colorToBaseMs: elapsedMs(color, pair.BaseReady),
  };
}

function artifactDelivery(pair, at) {
  if (!artifactStages.some(key => key in pair)) return undefined;
  // Validation of an existing buffer and reading another one are exclusive.
  const start = artifactInputStage(pair);
  const between = (from, to) => at(from) === null ? null : elapsedMs(pair[from], pair[to]);
  const storage = at("FullPixelsReady") === null ? null : pair.storage;
  const centered = centeredDelivery(pair, at);
  return {
    input: at(start) === null ? null : start === "FullReadStarted" ? "read" : "shared",
    inputAtMs: at(start), inputMs: between(start, "FullBytesReady"),
    bytesReadyAtMs: at("FullBytesReady"), decodeAtMs: at("FullDecodeStarted"),
    decodeMs: between("FullDecodeStarted", "FullPixelsReady"),
    bytesToPixelsMs: between("FullBytesReady", "FullPixelsReady"), pixelsAtMs: at("FullPixelsReady"),
    ...(storage ?? { storage: null, inputBytes: null, pixelBytes: null }),
    firstTileSentAtMs: at("FirstTileSent"), firstTileHandoffMs: between("FirstTileSent", "FirstTileMerged"),
    ...(centered !== undefined && { centered }),
    allTilesSentAtMs: at("FullTilesSent"), tileDeliveryMs: between("FullPixelsReady", "FullTilesSent"),
    finalHandoffMs: between("FullTilesSent", "FullMerged"),
  };
}

// A later hit can renew a serial and acquire a new pin. These are the last
// observed resource events, not the time the originating selection held it.
function neighborTimeline(entries, selected, left) {
  const producers = [];
  for (const entry of entries ?? []) {
    const { job, rank, generation, requested, started, finished, cancelled, cancelledUs } = entry;
    if (requested < selected) continue;
    const at = us => us >= requested ? elapsedMs(selected, us) : null;
    const resource = (lease, read) => lease ? {
      serial: lease.serial, openPins: lease.openPins,
      lastReleaseAtMs: at(lease.released), lastUnpinAtMs: at(lease.unpinned),
      ...(read && { cancelledRead: {
        bytes: read.bytes, copiedBytes: read.copiedBytes,
        readAtMs: at(read.started), cancelledAtMs: at(read.observed), unpinnedAtMs: at(read.unpinned),
        cancelToUnpinUs: read.unpinned - read.observed,
        leaveToUnpinUs: Number.isSafeInteger(left) && read.started <= left && left <= read.observed ?
          read.unpinned - left : null,
      } }),
    } : null;
    producers.push({ job, rank, generation, requestAtMs: at(requested), queuedAtMs: at(entry.queued), startAtMs: at(started),
      ...(entry.rawPermit && { rawPermit: entry.rawPermit }),
      ...(entry.reusedRawJob !== undefined && { reusedRawJob: entry.reusedRawJob }),
      ...(entry.withdrawal && { withdrawal: entry.withdrawal }),
      endAtMs: at(finished), cancelled, cancelledAtMs: at(cancelledUs),
      cancelToEndUs: cancelledUs === null ? null : finished - cancelledUs,
      resource: resource(entry.resource, entry.cancelledRead),
      ...(entry.firstResource && { firstResource: resource(entry.firstResource) }),
    });
  }
  return producers;
}

// Use the trace clock throughout. Keep one entry per selection, including
// the middle of a run, without repeating it in every slowest-sample group.
function timeline(results, requests, trace, senders) {
  if (!results.some(row => "focusReady" in row ||
      Number.isSafeInteger(requests.get(String(row.selection))?.Selected))) return null;
  const native = nativeZoomSessions(trace);
  return results.map(({ selection, firstLayer, fullReady, focusReady, viewportReady }) => {
    const target = focusReady === undefined ? {} : { fullReady, focusReady, viewportReady };
    const sender = senders.get(selection);
    if (sender) target.handedOffFrom = sender;
    const pair = requests.get(String(selection));
    if (pair?.neighborRequests) target.neighborOrder = neighborOrder(pair);
    if (!Number.isSafeInteger(pair?.Selected)) return { selection, ...target, stagesMs: null };
    const at = key => key === null ? null : elapsedMs(pair.Selected, pair[key]);
    const request = kind => {
      const atMs = at(kind);
      if (atMs === null) return null;
      const id = kind + "-" + selection;
      const preview = native.preview.get(id);
      const detail = native.full.get(id);
      if (preview && kind === "loupe" && preview.admissionUs !== null) {
        return { atMs, level: "Preview", ...preview };
      }
      if (detail && detail.admissionUs !== null) return { atMs, level: "Full", ...detail };
      return null;
    };
    const heif = at("heif") === null ? null : native.heif.get("full-" + selection);
    const neighbors = neighborTimeline(native.neighborProducers?.get(selection), pair.Selected, pair.SelectionEnded);
    const cancelled = cancelledRegions(pair);
    const jpegFit = jpegFitDelivery(pair);
    const artifact = "strip" in pair ? undefined : artifactDelivery(pair, at);
    const tiffStrip = tiffStripDelivery(pair, at);
    const summary = observedTileQueue(pair);
    const tileHandoff = heifTileHandoff(pair, heif?.tileCompletion, summary);
    const ended = at("SelectionEnded");
    const worker = at("FullWorkerEnded");
    const tracked = "SelectionEnded" in pair || "FullWorkerEnded" in pair;
    return {
      selection, firstLayer, ...target,
      stagesMs: {
        baseRead: at("BaseReadStarted"), baseBytes: at("BaseBytesReady"),
        input: at("ZoomInput"), firstLayer: at("FirstLayer"), baseReady: at("BaseReady"),
        response: at("ResponseProxy"), firstTile: at("FirstTileMerged"), focus: at("FocusProxy"),
        ...("FirstZoomTileLayer" in pair && { firstZoomTileLayer: at("FirstZoomTileLayer") }),
        viewport: at("ViewportProxy"), fullMerged: at("FullMerged"),
        ...(tracked && { selectionEnded: ended, fullWorkerEnded: worker }),
      },
      ...(tracked && { fullWorkerAfterLeaveMs: ended === null || worker === null ? null :
        elapsedMs(pair.SelectionEnded, Math.max(pair.SelectionEnded, pair.FullWorkerEnded)) }),
      ...(jpegFit && { jpegFit }),
      ...(artifact && { artifact }),
      ...(tiffStrip && { tiffStrip }),
      ...(summary && { tileQueue: summary.queue }),
      ...(neighbors.length && { neighborProducers: neighbors }),
      ...(cancelled.length && { cancelledRegions: cancelled }),
      ...(pair.views && { views: pair.views }),
      loupe: request("loupe"), full: request("full"),
      heif: heif ? { atMs: at("heif"), queueMs: heif.queueMs, workerMs: heif.workerMs,
        requestToCancelMs: heif.requestToCancelMs ?? null,
        ...(heif.cancelToEndMs !== undefined && { cancelToEndMs: heif.cancelToEndMs }), ...heif.timings,
        ...(tileHandoff && { tileHandoff }) } : null,
    };
  });
}

// Only RGB conversion that reached a tile has three simultaneous capacities.
function neighborPreparation(row) {
  const { prepare_encoded_bytes: encodedBytes, prepare_rgb_bytes: rgbBytes,
    prepare_bgra_bytes: bgraBytes, prepare_status: status } = row;
  if ([encodedBytes, rgbBytes, bgraBytes, status].every(v => v === undefined)) return;
  const totalBytes = encodedBytes + rgbBytes + bgraBytes;
  if (![rgbBytes, bgraBytes, totalBytes].every(v => Number.isSafeInteger(v) && v > 0) ||
      !Number.isSafeInteger(encodedBytes) || encodedBytes < 0 ||
      !["complete", "cancelled", "skipped", "error"].includes(status) || "handed_to" in row ||
      !Number.isSafeInteger(row.source_bytes) || (encodedBytes ? encodedBytes < row.source_bytes : row.neighbor !== 0) ||
      row.pixel_bytes !== (status === "complete" ? bgraBytes : 0)) {
    throw new Error("Invalid neighbor preparation");
  }
  return { status, encodedBytes, rgbBytes, bgraBytes, totalBytes };
}

// Attribute conversion to the selection that requested it, even when the
// worker finishes after leave. A returned buffer is not evidence of a hit.
function neighborDecodes(measurements, count) {
  const grouped = new Map();
  const preparations = [];
  const joined = new Map();
  const senders = new Map();
  // The two workers can report in either order. Pair them before grouping by delay.
  for (const { predecoded, selection } of measurements) {
    if (predecoded !== "joined") continue;
    if (!Number.isSafeInteger(selection) || selection < 2 || selection > count || joined.has(selection)) {
      throw new Error("Invalid or duplicate neighbor join");
    }
    joined.set(selection, "unconfirmed");
  }
  for (const row of measurements) {
    if (!("neighbor" in row && "decode_us" in row)) continue;
    const { selection, neighbor: rank, decode_us: us, current } = row;
    if (![selection, rank, us].every(Number.isSafeInteger) || selection < 1 || selection > count ||
        rank < 0 || us < 0 || !["true", "false"].includes(current)) throw new Error("Invalid neighbor decode");
    const entries = grouped.get(selection) ?? [];
    if (entries.some(entry => entry.rank === rank)) throw new Error("Duplicate neighbor decode");
    for (const key of ["source_bytes", "pixel_bytes"]) {
      if (key in row && (!Number.isSafeInteger(row[key]) || row[key] < 0)) throw new Error("Invalid neighbor bytes");
    }
    const entry = { rank, decodeUs: us, current: current === "true",
      sourceBytes: row.source_bytes ?? null, pixelBytes: row.pixel_bytes ?? null };
    const preparation = neighborPreparation(row);
    if (preparation) preparations.push({ selection, rank, ...preparation });
    if ("handed_to" in row) {
      const target = row.handed_to;
      if (!Number.isSafeInteger(target) || target <= selection || target > count || senders.has(target) || entry.current) {
        throw new Error("Invalid or duplicate neighbor handoff");
      }
      // Reserve unpaired targets for duplicate checks without attributing their work.
      senders.set(target, joined.has(target) ? { selection, rank, decodeUs: us } : null);
      entry.handedTo = target;
      entry.handoff = joined.has(target) ? "handedOff" : "unconfirmed";
      if (joined.has(target)) joined.set(target, "confirmed");
    }
    entries.push(entry);
    grouped.set(selection, entries);
  }
  // Early captures had only the consumer marker. Do not guess which prior
  // conversion supplied the pixels or count a possible donor as wasted work.
  let lastUnconfirmed = 0;
  for (const [target, status] of joined) {
    if (status === "unconfirmed") lastUnconfirmed = Math.max(lastUnconfirmed, target);
  }
  for (const [owner, entries] of grouped) {
    if (owner >= lastUnconfirmed) continue;
    for (const entry of entries) {
      if (!entry.current) entry.handoff ??= "unconfirmed";
    }
  }
  return { grouped, joined, senders, preparations };
}

function neighborWork(rows) {
  const decodes = rows.flatMap(row => row.neighborDecodes);
  if (!decodes.length) return null;
  function work(entries) {
    const sum = key => entries.every(e => e[key] !== null) ? entries.reduce((n, e) => n + e[key], 0) : null;
    return { count: entries.length, elapsedMs: sum("decodeUs") / 1000, sourceBytes: sum("sourceBytes"),
      pixelBytes: sum("pixelBytes"), decodeMs: distribution(entries.map(e => e.decodeUs / 1000)) };
  }
  const groups = Map.groupBy(decodes, e => e.handoff ?? (e.current ? "current" : "superseded"));
  return { current: work(groups.get("current") ?? []), superseded: work(groups.get("superseded") ?? []),
    handedOff: groups.has("handedOff") ? work(groups.get("handedOff")) : null,
    unconfirmed: groups.has("unconfirmed") ? work(groups.get("unconfirmed")) : null };
}

function panMeasurements(scenario, take, has, legacy, run, selection) {
  const out = take("pan_proxy_ms");
  const back = take("pan_proxy_ms");
  // Early corner replays did not record a horizontal offset.
  if (out.pan_step !== 1 || back.pan_step !== 2 ||
      (scenario === "pan-step" && out.offset_px !== 1024) ||
      (("offset_px" in out || "offset_px" in back) &&
        (!Number.isFinite(out.offset_px) || out.offset_px < 0 || back.offset_px !== 0))) {
    throw new Error(`Run ${run}: invalid pan at selection ${selection}`);
  }
  const motion = { panOut: out.pan_proxy_ms, panBack: back.pan_proxy_ms };
  if (scenario === "pan-step" && has("fit_proxy_ms")) {
    const fit = take("fit_proxy_ms");
    if (fit.fit_tiles !== 0) throw new Error("Native tiles retained at Fit");
    motion.fit = fit.fit_proxy_ms;
    // Only paged JPEGs return to Fit. Older probes ended there.
    if (!legacy || has("fit_preview_proxy_ms")) {
      motion.fitPreview = take("fit_preview_proxy_ms").fit_preview_proxy_ms;
      motion.rezoom = take("rezoom_proxy_ms").rezoom_proxy_ms;
      if (motion.fitPreview < motion.fit) throw new Error("Preview preceded Fit");
    }
  }
  return motion;
}

// Rapid replay advances on a timer and zooms only the last selection. A
// repeated click restarts the timer without leaving the current producer.
function navigationSteps(events, count, intervalMs, labelled) {
  let selection = 1;
  const steps = events.slice(0, -stages.length).map(row => {
    if (row.reselect === selection && Object.keys(row).length === 2 &&
        Number.isFinite(row.after_ms) && row.after_ms >= intervalMs) {
      return { reselect: selection, after: row.after_ms };
    }
    if (row.selection !== selection || Object.keys(row).length !== 3 ||
        !Number.isFinite(row.leave_ms) || row.leave_ms < intervalMs ||
        !["true", "false"].includes(row.cancelled)) throw new Error("Invalid GPUI navigation step");
    selection++;
    return { selection: row.selection, leave: row.leave_ms, cancelled: row.cancelled === "true" };
  });
  if (selection !== count) throw new Error("Missing or duplicate GPUI navigation steps");
  const dwell = steps.map(step => step.leave ?? step.after);
  // Raw logs and old manifests have no scenario. Do not silently include
  // a 500 ms tour in the 80 ms sample when every step fits both.
  if (!labelled && !dwell.length) throw new Error("Missing GPUI navigation steps");
  if (!labelled && intervalMs === 80 && dwell.every(ms => ms >= 500)) {
    throw new Error("Ambiguous GPUI rapid timing, check for a tour");
  }
  return { intervalMs, steps, cancelled: steps.filter(step => step.cancelled).length, dwellMs: distribution(dwell) };
}

function targetAtInput({ focus_ready: focus, viewport_ready: viewport }) {
  if (focus === undefined && viewport === undefined) return {};
  if (focus === "unknown" && viewport === "unknown") return { focusReady: null, viewportReady: null };
  if (!["true", "false"].includes(focus) || !["true", "false"].includes(viewport) ||
      (viewport === "true" && focus !== "true")) {
    throw new Error("Invalid GPUI target coverage at zoom input");
  }
  return { focusReady: focus === "true", viewportReady: viewport === "true" };
}

function windowConditions(input, response) {
  const { window_pt: windowPt, input_view_pt: view, input_scale: scale, refresh_ns: refreshNs } = input;
  const { layer_view_pt: layerViewPt } = response;
  if ([windowPt, view, scale, refreshNs, layerViewPt].every(value => value === undefined)) return;
  // Older JSON writers converted the literal "0x0" to numeric zero.
  const inputViewPt = view === 0 ? "0x0" : view;
  const size = value => typeof value === "string" && /^\d+(\.\d+)?x\d+(\.\d+)?$/.test(value) &&
    value.split("x").every(n => Number.isFinite(+n) && +n > 0);
  if (!size(windowPt) || !size(layerViewPt) || (inputViewPt !== "0x0" && !size(inputViewPt)) ||
      !Number.isFinite(scale) || scale <= 0 ||
      (refreshNs !== "unknown" && (!Number.isSafeInteger(refreshNs) || refreshNs <= 0))) {
    throw new Error(`Invalid GPUI display at selection ${input.selection}`);
  }
  return { windowPt, inputViewPt, layerViewPt, scale, refreshNs };
}

function selections(measurements, run, scenario, {
  resources, files, windowCount = files?.length, trace = [], legacy = false, text, compare = false,
}) {
  const interval = navigationIntervals.get(scenario);
  if (measurements.some(row => "zoom_stall" in row)) throw new Error("GPUI window replay stalled");
  if (measurements.some(row => ("focus_ready" in row || "viewport_ready" in row) && !("input_ms" in row))) {
    throw new Error("GPUI target coverage outside zoom input");
  }
  const proxy = measurements.some(row => "proxy" in row) ? "layer" : "state";
  if (proxy === "layer" && measurements.some(row => "input_ms" in row ? row.proxy !== "layer" : "proxy" in row)) {
    throw new Error("Expected a layer proxy on every GPUI zoom input");
  }
  if (interval && files) {
    const ids = replaySelections(files, measurements);
    if (!ids) throw new Error("Invalid GPUI navigation sequence");
    files = files.filter((_, i) => ids[i] !== ids[i - 1]);
    windowCount = files.length;
  } else if (!interval && measurements.some(row => "reselect" in row)) {
    throw new Error("Cannot pool reselections with sequential zooms");
  }
  const events = measurements.filter(row =>
    "leases" in row || "reads" in row || "offscreen_finished" in row || "reselect" in row ||
    ("selection" in row && !("neighbor" in row) && !("original" in row) && !("predecoded" in row)) ||
    clocks.some(stage => stage in row) || "pan_step" in row || "fit_tiles" in row || "offset_px" in row);
  const end = events.pop();
  if (end?.leases !== 0 || end.reads !== 0 || "selection" in end || "reselect" in end ||
      ("offscreen_finished" in end) !== (windowCount === undefined)) {
    throw new Error(`Run ${run}: missing completion or outstanding leases/reads`);
  }
  const requests = loupeRequests(trace, measurements);
  if (text !== undefined) resources = logResources(text, measurements, requests);
  const budgets = decodeBudgets(trace);
  if (budgets) resources = { ...resources, decodeBudgets: budgets };
  const memoryPressure = memoryPressureEvents(trace);
  if (memoryPressure) resources = { ...resources, memoryPressure };
  // The registry counts encoded payload lengths until the lease report.
  // File-backed entries contribute zero. This peak has no frame or selection.
  if ("peak_encoded" in end) {
    if (!Number.isSafeInteger(end.peak_encoded) || end.peak_encoded < 0) {
      throw new Error("Invalid peak_encoded measurement");
    }
    resources = { ...resources, peakEncodedBytes: end.peak_encoded };
  }
  // Offscreen completion counts input paths. The window footer already
  // counts media selections, so only subtract repeated clicks offscreen.
  let count = windowCount ?? end.offscreen_finished;
  if (interval && windowCount === undefined && Number.isSafeInteger(count)) {
    count -= events.filter(row => "reselect" in row).length;
  }
  const minimum = interval ? count - 1 + stages.length : count * stages.length;
  if (!Number.isSafeInteger(count) || count < 1 || events.length < minimum) {
    throw new Error(`Run ${run}: missing or duplicate zoom events`);
  }
  const { grouped: neighbors, joined, senders, preparations } = neighborDecodes(measurements, count);
  // Earlier selections in a rapid sequence have no zoom sample of their own.
  if (preparations.length) resources = { ...resources, neighborPreparations: preparations };
  const shared = new Set(measurements.filter(row => row.original === "shared").map(row => row.selection));
  // Only a selected Full consuming the pixels is a hit. Older markers had no selection ID.
  const predecoded = new Set(measurements.filter(row => row.predecoded === "hit").map(row => row.selection));
  for (const target of joined.keys()) {
    if (predecoded.has(target)) throw new Error("Conflicting neighbor hit and join");
  }
  const previews = Map.groupBy(measurements.filter(row => Number.isSafeInteger(row.sample)), row => row.sample);
  const navigation = interval && navigationSteps(events, count, interval, files && !legacy);
  const panning = scenario === "pan" || scenario === "pan-step";
  let cursor = navigation?.steps.length ?? 0;
  const all = Array.from({ length: count }, (_, i) => {
    const selection = i + 1;
    const pair = requests.get(String(selection)) ?? {};
    // Compare only trace timestamps. Never substitute a rounded probe measurement.
    const selectedToFirstLayerMs = elapsedMs(pair.Selected, pair.FirstLayer);
    const firstLayer = selectedToFirstLayerMs === null ? "unknown" : pair.firstLayer;
    const neighborDecodes = neighbors.get(selection) ?? [];
    if (navigation && selection < count) return { selection, firstLayer, neighborDecodes };
    const take = key => {
      const row = events[cursor++];
      if (row?.selection !== selection || "reselect" in row || !Number.isFinite(row[key]) || row[key] < 0 ||
          clocks.some(other => other !== key && other in row) ||
          ("pan_step" in row) !== (key === "pan_proxy_ms") || ("fit_tiles" in row) !== (key === "fit_proxy_ms") ||
          ("offset_px" in row && key !== "pan_proxy_ms")) {
        throw new Error(`Run ${run}: invalid ${key} at selection ${selection}`);
      }
      return row;
    };
    const event = take("input_ms");
    const { delay_ms: delay, base, full_ready: ready, input_ms: input } = event;
    const responseEvent = take("response_proxy_ms");
    const { response_proxy_ms: response, response_layer_ms: layer } = responseEvent;
    if ("response_layer_ms" in responseEvent &&
        (!Number.isFinite(layer) || layer < 0 || layer > response)) {
      throw new Error(`Run ${run}: invalid response_layer_ms at selection ${selection}`);
    }
    const focus = take("focus_proxy_ms").focus_proxy_ms;
    const viewport = take("viewport_proxy_ms").viewport_proxy_ms;
    const motion = panning ?
      panMeasurements(scenario, take, key => events[cursor]?.[key] !== undefined, legacy, run, selection) : {};
    // Both Fit clocks start at the same input.
    const elapsed = input + viewport + (motion.panOut ?? 0) + (motion.panBack ?? 0) +
      (motion.fitPreview ?? motion.fit ?? 0) + (motion.rezoom ?? 0);
    const { leave_ms: leave, cancelled } = take("leave_ms");
    // Input and leave start at selection. Each clock rounds to 0.01 ms.
    if (delay !== (navigation ? 0 : delays[i % delays.length]) || input < delay ||
        response > focus || focus > viewport || leave + (panning ? 0.05 : 0.02) < elapsed ||
        !["true", "false"].includes(base) || !["true", "false"].includes(ready) ||
        cancelled !== "false") {
      throw new Error(`Run ${run}: invalid zoom events at selection ${selection}`);
    }
    const samples = previews.get(selection);
    const reused = samples?.length === 1 ? samples[0].preview_reused : undefined;
    // A saved window report can come from either OS. Never expose a path
    // component after a dotted directory, even for extensionless files.
    const format = win32.extname(files?.[i] ?? "").slice(1).toUpperCase() || "unknown";
    return { run, selection, format, delay, base: base === "true", fullReady: ready === "true",
      ...(compare && { display: windowConditions(event, responseEvent) }),
      ...targetAtInput(event),
      loupeRequest: Number.isSafeInteger(pair.loupe) ? pair.loupeOutcome ?? "unknown" : "unknown",
      loupeToFullRequestMs: elapsedMs(pair.loupe, pair.full),
      firstLayer,
      selectedToInputMs: elapsedMs(pair.Selected, pair.ZoomInput),
      selectedToFirstLayerMs,
      selectedToBaseReadyMs: elapsedMs(pair.Selected, pair.BaseReady),
      ...(layer === undefined ? {} : { responseLayerMs: layer,
        layerToResponseMs: Number((response - layer).toFixed(2)) }),
      zoomInputToResponseProxyMs: elapsedMs(pair.ZoomInput, pair.ResponseProxy),
      selectedToFullMergedMs: elapsedMs(pair.Selected, pair.FullMerged),
      // A Full already present at input has no post-input merge to time.
      zoomInputToFullMergedMs: ready === "true" ? null : elapsedMs(pair.ZoomInput, pair.FullMerged),
      baseReadMs: elapsedMs(pair.BaseReadStarted, pair.BaseBytesReady),
      baseBytesToPageSourceMs: elapsedMs(pair.BaseBytesReady, pair.PageSourceReady),
      pageSourceHandoffMs: elapsedMs(pair.PageSourceReady, pair.PageSourceMerged),
      ...firstRegion(pair),
      originalShared: shared.has(selection) ? true : null,
      predecodedHit: predecoded.has(selection) ? true : null,
      predecodedJoin: joined.get(selection) ?? null,
      neighborDecodes,
      preview: reused === "true" ? "reused" : reused === "false" ? "notReused" : "unknown",
      input, response, focus, viewport, ...motion, leave };
  });
  if (cursor !== events.length) throw new Error(`Run ${run}: unexpected zoom events`);
  if (navigation) navigation.neighborWork = neighborWork(all.slice(0, -1));
  const scan = scanSummary(measurements, end.offscreen_finished);
  const results = navigation ? all.slice(-1) : all;
  const timings = timeline(all, requests, trace, senders);
  for (const row of results) {
    const pair = requests.get(String(row.selection));
    const delivery = timings?.[row.selection - 1];
    row.fullRequest = fullAdmission(pair, delivery);
    if (compare) Object.assign(row, comparisonPhases(pair, delivery));
  }
  return { proxy, results, navigation, timeline: timings, resources, scan };
}

// A projection hit can require a fresh read. A successful neighbor claim
// can follow either input path without a second foreground decode.
function comparisonPhases(pair, delivery) {
  const phases = { fullInput: "unknown" };
  if (delivery?.jpegFit) phases.jpegFitDecodeMs = delivery.jpegFit.decodeMs;
  const artifact = delivery?.artifact;
  if (!artifact?.input || pair.invalidArtifact || !orderedArtifact(pair, { allowTies: true })) return phases;
  return { ...phases, fullInput: artifact.input, fullInputMs: artifact.inputMs,
    fullBytesToPixelsMs: artifact.bytesToPixelsMs,
    ...(artifact.decodeMs !== null && { fullDecodeAtMs: artifact.decodeAtMs, fullDecodeMs: artifact.decodeMs }) };
}

// Validate a single window before the runner publishes the batch. The
// completion counter counts selections, including those left before zoom.
export function windowReplayCount(measurements, run, scenario, files) {
  const session = selections(measurements, run, scenario, { files });
  metalZoomReport(measurements, session);
  return session.results.at(-1).selection;
}

// Direct sessions bypass the artifact queue. Require a verified session
// and leave contradictory traces out of the ordinary hit and enqueue groups.
function fullAdmission(pair, delivery) {
  if (!pair) return "unknown";
  if ("strip" in pair) return delivery?.tiffStrip ? "tiff_strip" : "unknown";
  if (delivery?.heif) return "fullOutcome" in pair ? "unknown" : "heif";
  return Number.isSafeInteger(pair.full) ? pair.fullOutcome ?? "unknown" : "unknown";
}

// A legacy capture or an unknown target cannot be counted as a miss or
// silently removed from the denominator when comparing input timings.
function targetRates(rows) {
  const focusReady = rows.filter(row => row.focusReady).length;
  const viewportReady = rows.filter(row => row.viewportReady).length;
  const targetUnknown = rows.filter(row => row.focusReady == null).length;
  return { focusReady, viewportReady, targetUnknown,
    focusReadyRate: targetUnknown ? null : focusReady / rows.length,
    viewportReadyRate: targetUnknown ? null : viewportReady / rows.length };
}

function distributions(rows, keys) {
  return Object.fromEntries(keys.map(key =>
    [key, distribution(rows.map(row => row[key]).filter(Number.isFinite))]));
}

function zoomSummary(rows) {
  const fullReady = rows.filter(row => row.fullReady).length;
  // Preserve the original summary shape for captures predating coverage.
  const coverage = rows.some(row => "focusReady" in row) ? targetRates(rows) : {};
  return { count: rows.length, fullReady, fullReadyRate: fullReady / rows.length,
    ...coverage, ...zoomResponses(rows),
    ...distributions(rows, ["input", "response", "responseLayerMs", "layerToResponseMs", "focus", "viewport",
      "selectedToFullMergedMs", "zoomInputToFullMergedMs"]) };
}

function summarize(rows) {
  const metrics = ["loupeToFullRequestMs", "selectedToInputMs", "selectedToFirstLayerMs", "selectedToBaseReadyMs",
    "zoomInputToResponseProxyMs", "baseReadMs", "baseBytesToPageSourceMs", "pageSourceHandoffMs",
    ...regionMetrics, "leave"];
  if ("panOut" in rows[0]) metrics.push("panOut", "panBack", "fit", "fitPreview", "rezoom");
  return { ...zoomSummary(rows),
    originalSharedCount: rows.filter(row => row.originalShared).length || null,
    predecodedHitCount: rows.filter(row => row.predecodedHit).length || null,
    predecodedJoinedCount: rows.filter(row => row.predecodedJoin === "confirmed").length || null,
    unconfirmedJoinCount: rows.filter(row => row.predecodedJoin === "unconfirmed").length || null,
    neighborWork: neighborWork(rows),
    ...distributions(rows, metrics) };
}

function group(rows, key, summarizeGroup = summarize) {
  return Object.fromEntries(Array.from(Map.groupBy(rows, key),
    ([name, subset]) => [name, summarizeGroup(subset)]));
}

// A prepared Full and a live handoff can both arrive after zoom input.
// Neither can be inferred from the Fit cache or compressed input sharing.
function predecodeSource(row) {
  if (row.predecodedHit) return "hit";
  if (row.predecodedJoin === "confirmed") return "joined";
  return row.predecodedJoin ? "unconfirmedJoin" : "unknown";
}

function summarizeDelay(rows) {
  const observed = rows.some(row => row.predecodedHit || row.predecodedJoin);
  const admitted = rows.some(row => row.loupeRequest !== "unknown" || row.fullRequest !== "unknown");
  return { ...summarize(rows), byPreview: group(rows, row => row.preview, zoomSummary),
    byFirstLayer: group(rows, row => row.firstLayer, zoomSummary),
    byCoreRequest: admitted ? group(rows, row => row.loupeRequest + "/" + row.fullRequest, zoomSummary) : null,
    byPredecode: observed ? group(rows, predecodeSource, zoomSummary) : null };
}

// Count unknown coverage even when one arm predates the input markers.
// Opposing changes across cache states can cancel in the format total.
function pairedRates(pairs, arm) {
  const rows = pairs.map(pair => pair[arm]);
  return { fullReadyRate: rows.filter(row => row.fullReady).length / rows.length, ...targetRates(rows) };
}

// Window captures include the file order. Pair by capture, run, then input
// position so repeated visits to one file retain their own timings.
function compareWindows(runs, sizes, scenario, proxy) {
  const pairs = [];
  let offset = 0;
  for (let file = 0; file < sizes.length; file += 2) {
    const n = sizes[file];
    for (let i = 0; i < n; i++) {
      const candidate = runs[offset + n + i];
      for (const [j, baseline] of runs[offset + i].entries()) {
        pairs.push({ session: offset / 2 + i + 1, baseline, candidate: candidate[j] });
      }
    }
    offset += n * 2;
  }
  // With no base at input, a thumbnail and a photo can still win different
  // races. Keep mismatched pairs visible without pooling their latencies.
  const state = row => ({ base: row.base, fullReady: row.fullReady, firstLayer: row.firstLayer,
    loupeRequest: row.loupeRequest, fullRequest: row.fullRequest, fullInput: row.fullInput,
    preview: row.preview, predecode: predecodeSource(row) });
  const key = ({ baseline, candidate }) =>
    JSON.stringify([state(baseline), state(candidate), "fit" in baseline, "rezoom" in baseline]);
  const displays = runs[0].filter(row => row.display).map(({ selection, display }) => ({ selection, ...display }));
  return { mode: "window", scenario, proxy, timeUnit: "ms", sessionPairs: offset / 2, count: pairs.length,
    ...(displays.length && { displays }),
    byFormatAndDelay: group(pairs, ({ baseline }) => baseline.format + "/" + baseline.delay, rows => ({
      count: rows.length, baseline: pairedRates(rows, "baseline"), candidate: pairedRates(rows, "candidate"),
      groups: Array.from(Map.groupBy(rows, key).values(), subset => pairedTimes(subset, state)),
    })) };
}

function pairedTimes(rows, state) {
  const sessionPairs = new Set(rows.map(row => row.session)).size;
  const { baseline, candidate } = rows[0];
  const group = { count: rows.length, sessionPairs,
    baseline: { ...state(baseline), ...pairedRates(rows, "baseline") },
    candidate: { ...state(candidate), ...pairedRates(rows, "candidate") } };
  const keys = ["input", "response", "focus", "viewport", "panOut", "panBack", "fit", "fitPreview", "rezoom"]
    .filter(key => key in baseline);
  if (rows.every(pair => "responseLayerMs" in pair.baseline && "responseLayerMs" in pair.candidate)) {
    keys.push("responseLayerMs", "layerToResponseMs");
  }
  const phases = ["jpegFitDecodeMs", "fullInputMs", "fullBytesToPixelsMs", "fullDecodeAtMs", "fullDecodeMs"];
  // Keep one-sided observations in individual samples. Only compute deltas
  // and percentiles over phases present in every pair in the group.
  const metrics = keys.concat(phases.filter(key =>
    rows.every(({ baseline, candidate }) => key in baseline && key in candidate)));
  const times = row => ({ fullReady: row.fullReady, focusReady: row.focusReady ?? null,
    viewportReady: row.viewportReady ?? null,
    ...Object.fromEntries(keys.concat(phases).filter(key => key in row).map(key => [key, row[key]])) });
  const samples = rows.map(({ session, baseline: a, candidate: b }) => ({
    session, selection: a.selection, baseline: times(a), candidate: times(b),
    delta: Object.fromEntries(metrics.map(key => [key, Number((b[key] - a[key]).toFixed(3))])),
  }));
  if (samples.length < 30 || sessionPairs < 3) return { ...group, samples };

  const slowest = arm => Object.fromEntries(metrics.map(key => [key, samples.reduce((a, b) =>
    a[arm][key] >= b[arm][key] ? a : b)]));
  return { ...group, first: samples[0], slowest: { baseline: slowest("baseline"), candidate: slowest("candidate") },
    baselineMs: distributions(samples.map(row => row.baseline), metrics),
    candidateMs: distributions(samples.map(row => row.candidate), metrics),
    deltaMs: distributions(samples.map(row => row.delta), metrics) };
}

export function gpuiZoomReport(inputs, scenario = "zoom", { compare = false } = {}) {
  const rapid = navigationIntervals.has(scenario);
  if (!rapid && !["zoom", "pan", "pan-step"].includes(scenario)) throw new Error("Invalid GPUI zoom scenario");
  if (!inputs.length || new Set(inputs).size !== inputs.length) throw new Error("Pass distinct GPUI zoom reports");
  if (compare && inputs.length % 2) throw new Error("Pass baseline and candidate reports in pairs");
  const sizes = [];
  const seen = compare && new Set();
  const scales = compare && new Map();
  let source;
  const sessions = [];
  const settings = {};
  function addSession(session, measurements) {
    const metal = metalZoomReport(measurements, session);
    if (sessions.length && Boolean(metal) !== Boolean(settings.metalPresentation)) {
      throw new Error("Cannot mix ordinary and Metal-instrumented GPUI windows");
    }
    if (metal) {
      if (source === "offscreen") throw new Error("Metal requires a window zoom replay");
      settings.metalPresentation = true;
      session.metal = metal;
    }
    sessions.push(session);
  }
  let sequence;
  let offscreenZoomStart;
  for (const text of inputs) {
    const kind = text.trimStart().startsWith("{") ? "window-report" :
      /^(?:smoke complete:|core stopped)/m.test(text) ? "window-log" : "offscreen";
    source ??= kind;
    if (kind !== source) throw new Error("Cannot mix GPUI window reports, window logs or offscreen runs");
    if (kind !== "window-report") {
      if (compare) throw new Error("Comparisons require GPUI window JSON reports");
      const lines = text.split(/\r?\n/);
      const run = sessions.length + 1;
      const options = { trace: lines, text };
      if (kind === "window-log") {
        options.windowCount = windowLogCount(lines, run);
      } else {
        const markers = lines.filter(line => line.startsWith("offscreen_zoom_start="));
        if (markers.length > 1 || (markers.length && markers[0] !== "offscreen_zoom_start=after_open")) {
          throw new Error("Invalid offscreen zoom start");
        }
        const start = markers.length ? "after_open" : "legacy";
        offscreenZoomStart ??= start;
        if (start !== offscreenZoomStart) throw new Error("Cannot mix offscreen zoom starts");
        options.legacy = start === "legacy";
      }
      const measurements = logRows(lines);
      addSession(selections(measurements, run, scenario, options), measurements);
      continue;
    }
    const { mode, scenario: recorded, files, samples, hifSharpen } = JSON.parse(text);
    if ((compare || recorded !== undefined) && recorded !== scenario) throw new Error("Cannot mix GPUI zoom scenarios");
    // Older window reports always forced sharpening off.
    if (hifSharpen !== undefined && typeof hifSharpen !== "boolean") throw new Error("Invalid GPUI hifSharpen");
    if (sessions.length && (settings.hifSharpen ?? false) !== (hifSharpen ?? false)) {
      throw new Error("Cannot mix GPUI HIF sharpening settings");
    }
    if (hifSharpen !== undefined) settings.hifSharpen = hifSharpen;
    sequence ??= JSON.stringify(files);
    if (mode !== (rapid ? "rapid" : "zoom") || !Array.isArray(files) || !files.length ||
        files.some(f => typeof f !== "string" || !f) ||
        !Array.isArray(samples) || !samples.length || sequence !== JSON.stringify(files)) {
      throw new Error("Expected matching GPUI zoom reports");
    }
    if (compare) {
      if (sizes.length % 2 && sizes.at(-1) !== samples.length) throw new Error("Different runs in paired GPUI window reports");
      sizes.push(samples.length);
    }
    for (const [index, sample] of samples.entries()) {
      if (sample.run !== index) throw new Error("Missing or duplicate window run");
      if (compare) {
        // A saved prefix and its final report can include the same process.
        const capture = JSON.stringify(sample);
        if (seen.has(capture)) throw new Error("Repeated GPUI window sample");
        seen.add(capture);
        if (sample.trace !== undefined && !completeTrace(sample.trace)) {
          throw new Error("Incomplete GPUI window trace");
        }
        // Preview callbacks may arrive out of order or never run. Compare
        // observed window scales at the same selection, without filling gaps.
        for (const row of sample.measurements) {
          if (!("sample" in row && "scale" in row)) continue;
          const { sample: id, scale } = row;
          if (!Number.isSafeInteger(id) || id < 1 || id > files.length || !Number.isFinite(scale) || scale <= 0) {
            throw new Error("Invalid GPUI window scale sample");
          }
          if (scales.has(id) && scales.get(id) !== scale) {
            throw new Error(`Different GPUI window scales at selection ${id}`);
          }
          scales.set(id, scale);
        }
      }
      const resources = { peakRssBytes: sample.peakRss ?? null, seconds: sample.seconds ?? null, retainedBytes: null };
      const session = selections(sample.measurements, sessions.length + 1, scenario,
        { resources, files, trace: sample.trace, legacy: recorded === undefined, compare });
      if (compare && session.proxy === "layer" && sample.trace) {
        for (const row of session.results) {
          const views = session.timeline?.[row.selection - 1]?.views;
          const expected = "rezoom" in row ? 5 : "panOut" in row ? 3 : 1;
          if (views?.length !== expected || views.some((v, i) => v.view !== i + 1 || v.layerOrder !== "ordered")) {
            throw new Error(`Invalid GPUI target layer at selection ${row.selection}`);
          }
        }
      }
      addSession(session, sample.measurements);
    }
  }
  const runs = sessions.map(session => session.results);
  const proxy = sessions[0].proxy;
  if (sessions.some(session => session.proxy !== proxy)) {
    throw new Error("Cannot mix GPUI state and layer proxies");
  }
  const workload = sessions[0].scan;
  const storage = JSON.stringify(workload?.storage);
  if (sessions.some(({ scan }) => scan?.mode !== workload?.mode || scan?.repeats !== workload?.repeats ||
      Boolean(scan?.uiAtZoomEnd) !== Boolean(workload?.uiAtZoomEnd) ||
      Boolean(scan?.video) !== Boolean(workload?.video) || JSON.stringify(scan?.storage) !== storage)) {
    throw new Error("Cannot mix GPUI scan workloads, storage, UI delivery, video, control and ordinary zoom runs");
  }
  if (rapid) {
    // Leaves are sequential. Only the position of repeated clicks can vary.
    const schedules = sessions.map(({ navigation }) =>
      JSON.stringify(navigation.steps.map(step => step.reselect ?? null)));
    if (new Set(schedules).size !== 1) throw new Error("Different GPUI navigation sequences");
  }
  if (runs.some(run => run.length !== runs[0].length)) throw new Error("Different zoom sequence lengths");
  if (runs.some(run => run.some((row, i) =>
      ("fit" in row) !== ("fit" in runs[0][i]) || ("rezoom" in row) !== ("rezoom" in runs[0][i])))) {
    throw new Error("Cannot mix different Fit and rezoom sequences");
  }
  if (compare) {
    for (const run of runs) {
      for (const [i, { selection, display }] of run.entries()) {
        if (JSON.stringify(display) !== JSON.stringify(runs[0][i].display)) {
          throw new Error(`Different GPUI displays at selection ${selection}`);
        }
        if (display && scales.has(selection) && display.scale !== scales.get(selection)) {
          throw new Error(`Different GPUI window scales at selection ${selection}`);
        }
      }
    }
    return { ...compareWindows(runs, sizes, scenario, proxy), ...settings };
  }
  const rows = runs.flat();
  const slowest = (run, metric) => run.reduce((a, b) => a[metric] >= b[metric] ? a : b);
  return { mode: source === "offscreen" ? "offscreen" : "window", source, scenario, proxy, ...settings, offscreenZoomStart,
    timeUnit: "ms", total: summarize(rows),
    byBase: group(rows, row => row.base ? "withBase" : "withoutBase"),
    byDelay: group(rows, row => row.delay, summarizeDelay),
    byFormatAndDelay: source === "window-report"
      ? group(rows, row => row.format + "/" + row.delay, summarizeDelay) : null,
    byReadiness: group(rows, zoomReadiness),
    byLoupeRequest: group(rows, row => row.loupeRequest), byPreview: group(rows, row => row.preview),
    byFirstLayer: group(rows, row => row.firstLayer),
    sessions: runs.map((run, i) => ({ resources: sessions[i].resources, timeline: sessions[i].timeline,
      ...(sessions[i].metal && { metal: sessions[i].metal }),
      ...(sessions[i].scan && { scan: sessions[i].scan }),
      ...(rapid && { navigation: sessions[i].navigation }),
      first: run[0], last: run.at(-1),
      slowestResponse: slowest(run, "response"),
      slowestFocus: slowest(run, "focus"), slowestViewport: slowest(run, "viewport") })) };
}

if (import.meta.main) {
  const files = process.argv.slice(2);
  const compare = files[0] === "--compare";
  if (compare) files.shift();
  const scenario = files[0]?.startsWith("--") ? files.shift().slice(2) : "zoom";
  const inputs = files.map(file => readFileSync(file, "utf8"));
  console.log(JSON.stringify(gpuiZoomReport(inputs, scenario, { compare }), null, 2));
}
