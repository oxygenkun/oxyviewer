// Offline only. Request IDs and job revisions are local to one Core process.
import { readFileSync } from "node:fs";

export function distribution(values) {
  if (!values.length) return null;
  values.sort((a, b) => a - b);
  const percentile = p => values[Math.ceil(p * values.length) - 1];
  return { count: values.length, p50: percentile(.5), p95: percentile(.95), max: values.at(-1) };
}

// Describe what the host could draw at input, independently of cache hits.
export function zoomReadiness(row) {
  if (!row.base) return "withoutBase";
  return row.fullReady ? "full" : "baseBeforeFull";
}

// The two-frame target applies only if the host could draw at input.
export function zoomResponses(rows) {
  return {
    responseWithBase: distribution(rows.filter(row => row.base).map(row => row.response)),
    responseWithoutBase: distribution(rows.filter(row => !row.base).map(row => row.response)),
  };
}

// The people pipeline has no preview job IDs. Claim and receive also time
// their terminal empty result, so only report samples for individual stages.
function peopleTimings(lines) {
  const stages = ["prepare_admission", "prepare_claim", "prepare_send_wait", "infer_receive_wait", "infer", "infer_send_wait", "save"];
  const samples = new Map(stages.map(stage => [stage, []]));
  for (const line of lines) {
    const match = /^analysis_timing stage=(\w+) ms=(\d+(?:\.\d+)?)$/.exec(line);
    if (match && Number.isFinite(Number(match[2]))) samples.get(match[1])?.push(Number(match[2]));
  }
  if (!stages.some(stage => samples.get(stage).length)) return null;
  return Object.fromEntries(stages.map(stage => [stage, distribution(samples.get(stage))]));
}

function optional(value) {
  const digits = /^Some\((\d+)\)$/.exec(value);
  return digits ? Number(digits[1]) : undefined;
}

// A consumer's initial class can differ from the tier at which its producer runs.
// The WebView adapter reserves Full/Preload for speculative requests.
function origin(row) {
  if (!row) return "unknown";
  if (row.purpose === "Neighbor" || row.id?.startsWith("neighbor-")) return "neighbor";
  if (row.purpose === "Selected" || /^(loupe|full)-/.test(row.id)) return "selected";
  if (row.priority === "Loupe") return "selected";
  if (row.priority === "Visible") return "visible";
  if (row.priority === "Nearby") return "nearby";
  if (row.priority === "Preload" && row.level === "Full") return "neighbor";
  if (row.priority === "Preload" && row.level === "Thumbnail") return "folder";
  return "unknown";
}

const producerKey = row => row.event?.startsWith("session_") ? "session-" + row.id : row.job;
const mediaOutcomes = new Set(["ok", "cancelled", "stale_cache", "stale_source", "budget",
  "io", "cache", "unavailable", "decode", "color", "other"]);

function recordInterval(samples, start, end) {
  if (Number.isSafeInteger(start) && start >= 0 && Number.isSafeInteger(end) && end >= start) {
    samples.push(end - start);
    return end - start;
  }
  return null;
}

// Both media calls share a first-decode timestamp. Only a first reply
// with no decode of its own can establish this interval.
function interimToDecodeUs(start, media, end) {
  if (media?.decode_us !== "None" || media.malformed || end?.malformed) return null;
  const returned = quantity(media.us), decoded = optional(end?.first_decode_us), finished = quantity(end?.us);
  return [start, returned, decoded, finished].every(Number.isSafeInteger) &&
    start >= 0 && start <= returned && returned <= decoded && decoded <= finished ? decoded - returned : null;
}

// Only the first backend that actually entered the RAW sensor slot is
// timed. Its release precedes validation, publication and worker teardown.
function rawPermitTimings(start, end) {
  if (start?.level !== "Full" || end?.raw_permit_request_us === undefined) return;
  const times = [start.us, end.raw_permit_request_us, end.raw_permit_grant_us,
    end.raw_permit_return_us, end.us].map(quantity);
  if (!times.every((us, i) => us !== undefined && (!i || times[i - 1] <= us))) return;
  const [begin, request, grant, returned, finish] = times;
  return { rawPermit: { startToRequestUs: request - begin, waitUs: grant - request,
    grantToReturnUs: returned - grant, returnToEndUs: finish - returned } };
}

// TIFF conversion can run after an interim reply. The row writer spans
// both source processing and PNG output, so keep decode timing separate.
function tiffTimings(start, end) {
  if (start?.level !== "Full" || end?.tiff_stage_us === undefined) return;
  const times = [start.us, end.tiff_stage_us, end.tiff_wait_us, end.tiff_source_us,
    end.tiff_encode_us, end.tiff_written_us, end.tiff_published_us, end.us].map(quantity);
  if (!times.every((us, i) => us !== undefined && (!i || times[i - 1] <= us))) return;
  const [begin, stage, wait, source, encode, written, published, finish] = times;
  const tiff = {
    startToStageUs: stage - begin, stagingUs: wait - stage, admissionUs: source - wait,
    sourceUs: encode - source, encodeUs: written - encode, publishUs: published - written,
    publishToEndUs: finish - published,
  };
  // File.write wall time is already included in encodeUs.
  const us = quantity(end.tiff_write_us), bytes = quantity(end.tiff_write_bytes);
  return { tiff, ...(us <= tiff.encodeUs && bytes > 0 && { tiffWrites: { us, bytes } }) };
}

// An abandoned PNG reports all writes before it stopped, including work
// before cancellation. Charge its original enqueue once, regardless of joins.
function partialTiffWrites(rows, requests, admissions, group) {
  const ends = rows.filter(row => row.event === "end" && row.cancelled === "true" && "tiff_partial_write_us" in row);
  if (!ends.length) return;
  const jobs = new Set(ends.map(row => row.job));
  const spans = Map.groupBy(rows.filter(row => jobs.has(row.job) &&
    (row.event === "start" || row.event === "end")), row => row.job);
  const owners = Map.groupBy(rows.filter(row =>
    ["enqueue", "hit", "join_pending", "join_active"].includes(row.event)), row => row.id);
  for (const end of ends) {
    const span = spans.get(end.job);
    const start = span.find(row => row.event === "start");
    const enqueue = admissions.get(end.job);
    const request = requests.get(enqueue?.id);
    if (!isU64(end.job) || span.length !== 2 || start?.level !== "Full" || request?.level !== "Full" ||
        !enqueue?.id || enqueue.id === "other" || owners.get(enqueue.id)?.length !== 1 ||
        [request, enqueue, start, end].some(row => row.malformed) ||
        Object.keys(end).some(key => key.startsWith("tiff_") && !key.startsWith("tiff_partial_"))) continue;
    const requested = quantity(request.us), queued = quantity(enqueue.queued_us);
    const begin = quantity(start.us), finish = quantity(end.us);
    const us = quantity(end.tiff_partial_write_us), bytes = quantity(end.tiff_partial_write_bytes);
    if (!(requested <= begin && us <= finish - begin) || bytes === undefined ||
        ("queued_us" in enqueue && !(requested <= queued && queued <= begin))) continue;
    const totals = group(request).tiffPartialWrites ??= { jobs: 0, bytes: 0, us: 0 };
    totals.jobs++;
    totals.bytes += bytes;
    totals.us += us;
  }
}

// Full sessions and file producers use the same workers. Compute the time
// all slots spent on cancelled work once, then intersect each selected
// producer's wait with it. An overlap of individual tails can span many waits.
function selectedFullWaits(rows, requests, admissions) {
  const starts = new Map();
  const ends = new Map();
  for (const row of rows) {
    const key = producerKey(row);
    switch (row.event) {
      case "start":
        if (row.level !== "Full") break;
        starts.set(key, row);
        break;
      case "session_start":
        starts.set(key, row);
        break;
      case "session_end":
      case "end":
        ends.set(key, row);
        break;
    }
  }
  const slots = Number(starts.values().next().value?.slots);
  if (!Number.isSafeInteger(slots) || slots < 1) return null;
  // Tauri snapshots the queue while the last HEIF session may still be open.
  // Its cancellation time is unknown. Only earlier waits are observable.
  let cutoff = Infinity;
  for (const [key, start] of starts) {
    if (!ends.has(key)) cutoff = Math.min(cutoff, Number(start.us));
  }
  const events = [];
  const waits = [];
  let cancelledBeforeStart = 0;
  let censored = 0;
  for (const [key, start] of starts) {
    const admission = admissions.get(key);
    const end = ends.get(key);
    const queued = Number(admission?.queued_us);
    const begin = Number(start.us);
    if (![queued, begin].every(Number.isSafeInteger)
      || queued < 0 || begin < queued || Number(start.slots) !== slots) return null;
    const selected = origin(requests.get(admission.id)) === "selected";
    if (begin >= cutoff) {
      if (selected) censored++;
      continue;
    }
    const finish = Number(end.us);
    if (!Number.isSafeInteger(finish) || finish < begin) return null;
    const cancelled = optional(end.cancelled_us);
    if (end.cancelled === "true") {
      if (cancelled === undefined || cancelled > finish) return null;
      events.push({ us: Math.max(cancelled, begin), delta: 1 }, { us: finish, delta: -1 });
    } else if (end.cancelled !== "false" || cancelled !== undefined) return null;
    if (!selected) continue;
    if (cancelled !== undefined && cancelled <= begin) {
      cancelledBeforeStart++;
      continue;
    }
    const wait = { queuedUs: begin - queued, saturatedUs: 0 };
    waits.push(wait);
    events.push({ us: queued, wait, sign: -1 }, { us: begin, wait, sign: 1 });
  }
  // Integrate the saturated portions of the timeline. Subtract its value at
  // admission from its value at start. Equal timestamps have zero duration.
  let previous = 0, unwinding = 0, saturated = 0;
  for (const event of events.sort((a, b) => a.us - b.us)) {
    if (unwinding >= slots) saturated += event.us - previous;
    previous = event.us;
    if (event.wait) event.wait.saturatedUs += event.sign * saturated;
    else unwinding += event.delta;
  }
  return { slots, censored, cancelledBeforeStart, affected: waits.filter(wait => wait.saturatedUs > 0).length,
    queuedUs: distribution(waits.map(wait => wait.queuedUs)),
    saturatedUs: distribution(waits.map(wait => wait.saturatedUs)) };
}

// A consumer can withdraw from a shared producer that keeps running. A
// negative reply still establishes when Core processed the withdrawal.
function consumerWithdrawal(events) {
  const cancels = events.filter(row => row.event === "cancel_request");
  if (cancels.length !== 1) return;
  const requests = events.filter(row => row.event === "request" || row.event === "heif_request");
  const [cancel] = cancels;
  if (requests.length !== 1 || requests[0].malformed || cancel.malformed ||
      !["true", "false"].includes(cancel.changed)) return;
  const requested = quantity(requests[0].us), withdrawn = quantity(cancel.us);
  if (!(requested <= withdrawn)) return;
  return { withdrawal: { requestToWithdrawalUs: withdrawn - requested, changed: cancel.changed === "true" } };
}

const storeKey = row => row.session + "/" + row.generation;
const storeSizeFields = ["peak_tiles", "peak_bytes", "discarded_bytes", "shared_frame_bytes"];

// The two maxima can occur at different times. Shared display pixels
// already contribute once to the payload while any crop remains unread.
function storeSizes(end, discarded) {
  const [peakTiles, peakBytes, discardedBytes, sharedFrameBytes] = storeSizeFields.map(key => quantity(end[key]));
  if (!(discarded <= peakTiles && discardedBytes <= peakBytes && sharedFrameBytes <= peakBytes) ||
      (peakTiles === 0 && peakBytes !== 0) || (discarded === 0 && discardedBytes !== 0)) return;
  return { peakTiles, peakBytes, discardedBytes, sharedFrameBytes };
}

// Store release can precede worker exit (Take) or follow it by a later
// session (Shared). A store binding alone cannot establish a release.
function tileStoreTiming(request, start, store, stores, complete) {
  if (!store || store.malformed || request.malformed || start.malformed ||
      !["Take", "Shared"].includes(store.access) || !isU64(/^heif-([1-9]\d*)$/.exec(store.session)?.[1]) ||
      !isU64(store.generation) || store.generation !== request.generation) return;
  const events = stores.get(storeKey(store));
  if (events?.filter(row => row.event === "heif_store").length !== 1) return;
  const requested = quantity(request.us), started = quantity(start.us), bound = quantity(store.us);
  if (!(requested <= started && started <= bound)) return;
  const { access } = store;
  const unknown = { tileStore: { access, requestToReleaseMs: null, reason: null, discarded: null } };
  const ends = events.filter(row => row.event === "heif_store_released");
  if (ends.length !== 1 || ends[0].malformed || ("id" in ends[0] && ends[0].id !== request.id)) return unknown;
  const [{ reason, discarded, us }] = ends;
  const count = quantity(discarded), released = quantity(us);
  if (!(bound <= released) || count === undefined ||
      !["taken", "cancelled", "replaced", "shutdown"].includes(reason) ||
      (access === "Shared" && (reason === "taken" || reason === "cancelled")) ||
      (reason === "taken" && count !== 0)) return unknown;
  const tileStore = { access, requestToReleaseMs: (released - requested) / 1000, reason, discarded: count,
    ...storeSizes(ends[0], count) };
  // The native completion callback holds the observer through publication.
  // Keep its exact clock for GPUI, even if notification follows the UI merge.
  const completeUs = quantity(complete?.us);
  const taken = reason === "taken" && bound <= completeUs && completeUs <= released;
  return { tileStore, ...(taken && { tileCompletion: { completeUs, noticeUs: released } }) };
}

// A native HEIF session can stream before decode finishes. Keep producer and
// host intervals separate and never use the order of lines as a clock.
function heifSessions(rows) {
  const sessions = new Map();
  const stores = Map.groupBy(rows.filter(row => row.event === "heif_store" || row.event === "heif_store_released"), storeKey);
  for (const [id, events] of Map.groupBy(rows, row => row.id)) {
    if (!id || id === "other" || !events.some(row => row.event === "session_start")) continue;
    const byStage = Map.groupBy(events, row => row.event === "loupe_stage" ? row.stage : row.event);
    const one = key => byStage.get(key)?.length === 1 ? byStage.get(key)[0] : undefined;
    if (!one("heif_request") || !one("session_start")) continue;
    const ms = (from, to, field = "us") => {
      const a = Number(one(from)?.[field]);
      const b = Number(one(to)?.us);
      return Number.isSafeInteger(a) && a >= 0 && Number.isSafeInteger(b) && b >= a ? (b - a) / 1000 : null;
    };
    const complete = one("heif_complete");
    const duration = key => /^\d+$/.test(complete?.[key]) ? Number(complete[key]) : null;
    const selection = /^full-(\d+)$/.exec(id)?.[1];
    const store = !byStage.has("request") &&
      tileStoreTiming(one("heif_request"), one("session_start"), one("heif_store"), stores, complete);
    const timings = {
      selection: selection ? Number(selection) : null,
      attempts: byStage.get("heif_attempt")?.length ?? null,
      gateWaitMs: duration("wait_ms"), decodeMs: duration("decode_ms"), publishMs: duration("publish_ms"),
      selectedToBaseMs: ms("Selected", "BaseReady"),
      selectedToInputMs: ms("Selected", "ZoomInput"),
      startToAttemptMs: ms("session_start", "heif_attempt"),
      attemptToFirstTileMs: ms("heif_attempt", "heif_first_tile"),
      firstTileToMergeMs: ms("heif_first_tile", "FirstTileMerged"),
      inputToFocusMs: ms("ZoomInput", "FocusProxy"),
      mergeToFocusMs: ms("FirstTileMerged", "FocusProxy"),
      focusToViewportMs: ms("FocusProxy", "ViewportProxy"),
      completeToFullMergeMs: ms("heif_complete", "FullMerged"),
      ...(store && { tileStore: store.tileStore }),
      ...consumerWithdrawal(events),
      cancelled: one("session_end")?.cancelled === "true" ? true : one("session_end")?.cancelled === "false" ? false : null,
    };
    const requested = quantity(one("heif_request").us), ended = quantity(one("session_end")?.us);
    const cancelled = timings.cancelled ? optional(one("session_end")?.cancelled_us) : undefined;
    const cancelledUs = requested <= cancelled && cancelled <= ended &&
      quantity(one("session_start").us) <= ended ? cancelled : undefined;
    sessions.set(id, { generation: one("heif_request").generation, timings, cancelledUs,
      ...(store?.tileCompletion && { tileCompletion: store.tileCompletion }),
      ...(cancelledUs !== undefined && { requestToCancelMs: (cancelledUs - requested) / 1000,
        cancelToEndMs: (ended - cancelledUs) / 1000 }),
      queueMs: ms("session_enqueue", "session_start", "queued_us"),
      workerMs: ms("session_start", "session_end") });
  }
  return sessions;
}

function traceFields(fields) {
  const row = Object.fromEntries(fields);
  // Object.fromEntries otherwise silently picks the last repeated field.
  if (Object.keys(row).length !== fields.length || fields.some(parts => parts.length !== 2)) row.malformed = true;
  return row;
}

function previewRows(lines) {
  return lines.filter(line => line.startsWith("preview_trace ")).map(line => {
    const fields = line.split(" ").slice(1).map(field => field.split("="));
    const row = traceFields(fields);
    // A broken optional size field must not invalidate independent timings.
    // Revalidate the release itself including its session and generation.
    if (row.malformed && row.event === "heif_store_released") {
      return traceFields(fields.filter(([key]) => !storeSizeFields.includes(key)));
    }
    return row;
  });
}

// Volume, producer and resource identifiers are opaque process-local u64s.
function isU64(value) {
  return /^(0|[1-9]\d{0,19})$/.test(value) && (value.length < 20 || value <= "18446744073709551615");
}

function quantity(value) {
  return isU64(value) && Number.isSafeInteger(Number(value)) ? Number(value) : undefined;
}

// A single grid update can consume several signals. Retain the host
// observations separately and never infer an initial level from silence.
export function memoryPressureEvents(lines) {
  const rows = previewRows(lines.filter(line => line.includes("event=memory_pressure") ||
    line.startsWith("preview_trace dropped=")));
  if (rows.length < 2 || rows.some(row => row.malformed) || rows.pop().dropped !== "0") return;
  const events = [];
  for (const row of rows) {
    const { stage, level } = row;
    const traceUs = quantity(row.us);
    if (row.event !== "memory_pressure" || traceUs === undefined) return;
    if (stage === "subscribed" && Object.keys(row).length === 3) {
      events.push({ traceUs, stage });
    } else if ((stage === "signal" || stage === "grid") && Object.keys(row).length === 4 &&
        ["Normal", "Warning", "Critical"].includes(level)) {
      events.push({ traceUs, stage, level });
    } else return;
  }
  return events;
}

// Each byte pool has its own high-water mark. Snapshotting the two
// simultaneously does not make their historical peaks additive.
export function decodeBudgets(lines) {
  const rows = previewRows(lines.filter(line => line.includes("event=decode_budget") ||
    line.startsWith("preview_trace dropped=")));
  if (rows.some(row => row.malformed) || rows.at(-1)?.dropped !== "0") return;
  rows.pop();
  if (rows.length === 1 && rows[0].event === "decode_budget" && rows[0].unavailable === "true" &&
      Object.keys(rows[0]).length === 2) return { unavailable: true };
  if (rows.length !== 2) return;
  const result = {};
  for (const row of rows) {
    const pool = row.pool === "conversion" ? "conversion" : row.pool === "pixel_input" ? "pixelInput" : null;
    if (!pool || pool in result || row.event !== "decode_budget" || Object.keys(row).length !== 9) return;
    const stats = {
      slotLimit: quantity(row.slot_limit), byteLimit: quantity(row.byte_limit),
      active: quantity(row.active), activeBytes: quantity(row.active_bytes),
      peakActive: quantity(row.peak_active), peakBytes: quantity(row.peak_bytes),
      activeAtPeakBytes: quantity(row.active_at_peak_bytes),
    };
    if (!Object.values(stats).every(Number.isSafeInteger) || !stats.slotLimit || !stats.byteLimit ||
        stats.active > stats.peakActive || stats.peakActive > stats.slotLimit ||
        stats.activeAtPeakBytes > stats.peakActive || stats.activeBytes > stats.peakBytes ||
        stats.peakBytes > stats.byteLimit || (!stats.active && stats.activeBytes) ||
        Boolean(stats.peakBytes) !== Boolean(stats.activeAtPeakBytes)) return;
    result[pool] = stats;
  }
  return result;
}

// A producer's source and the file supplying its pixels can live on
// different volumes. Never infer a file read from a queue event or pin.
function storageSummary(rows, admissions) {
  const volumes = new Map();
  const started = new Set();
  for (const row of rows) {
    if (row.malformed && row.volume !== undefined) return null;
    if (row.event !== "start" && row.event !== "file_read") continue;
    const volume = row.volume === "None" ? null : /^Some\((\d+)\)$/.exec(row.volume)?.[1];
    if (volume !== null && !isU64(volume)) return null;
    if (!volumes.has(volume)) volumes.set(volume, { waits: [], edges: [], mapped: null, stream: null });
    const stats = volumes.get(volume);
    if (row.event === "start") {
      const admission = admissions.get(row.job);
      if (!isU64(row.job) || started.has(row.job) || !admission || admission.malformed) return null;
      started.add(row.job);
      const from = quantity(admission.queued_us), to = quantity(row.us);
      const wait = recordInterval(stats.waits, from, to);
      if (wait === null) return null;
      if (wait) stats.edges.push({ us: from, delta: 1 }, { us: to, delta: -1 });
      continue;
    }

    // One pin may be read repeatedly, even within the same microsecond.
    const bytes = quantity(row.bytes), elapsed = quantity(row.elapsed_us);
    if (!isU64(row.serial) || !isU64(row.token) || bytes === undefined || elapsed === undefined ||
        !["true", "false"].includes(row.mapped)) return null;
    const reads = stats[row.mapped === "true" ? "mapped" : "stream"] ??=
      { completed: 0, bytes: null, elapsedUs: [], failed: 0, cancelled: 0 };
    if (row.copied_bytes !== undefined && row.outcome !== "Cancelled") return null;
    if (row.outcome === "Failed") reads.failed++;
    else if (row.outcome === "Cancelled") {
      // A legacy cancellation leaves the total unknown for this mode.
      if (row.copied_bytes === undefined) delete reads.cancelledBytes;
      else {
        const copied = quantity(row.copied_bytes);
        if (copied === undefined || copied > bytes) return null;
        if (!reads.cancelled || reads.cancelledBytes !== undefined) {
          reads.cancelledBytes = (reads.cancelledBytes ?? 0) + copied;
          if (!Number.isSafeInteger(reads.cancelledBytes)) return null;
        }
      }
      reads.cancelled++;
    } else if (row.outcome === "Complete") {
      reads.completed++;
      reads.bytes = (reads.bytes ?? 0) + bytes;
      if (!Number.isSafeInteger(reads.bytes)) return null;
      reads.elapsedUs.push(elapsed);
    } else return null;
  }
  if (!volumes.size) return null;
  return { volumes: Array.from(volumes, ([volume, { waits, edges, mapped, stream }]) => {
    // Count only observed [queued, start) intervals. Jobs without a start
    // could be pending or cancelled. Equal-time departures precede arrivals.
    let queued = 0, peak = 0;
    for (const edge of edges.sort((a, b) => a.us - b.us || a.delta - b.delta)) {
      queued += edge.delta;
      peak = Math.max(peak, queued);
    }
    for (const reads of [mapped, stream]) {
      if (reads) reads.elapsedUs = distribution(reads.elapsedUs);
    }
    return { volume, queueWaitUs: distribution(waits), peakQueued: waits.length ? peak : null, mapped, stream };
  }) };
}

// One immutable resource can be returned to several consumers. Match by
// process-local serial and native pin, never by path or arrival order.
function leaseSummary(rows, details) {
  if (rows.filter(row => row.event === "lease_begin").length !== 1) return null;
  const linked = new Set();
  const resources = new Map();
  const pins = new Map();
  const ended = new Set();
  const cacheWrites = { completed: 0, bytes: null, failed: 0, skipped: 0 };
  let reads = 0, publications = 0, unmatchedEnds = 0;
  for (const row of rows) {
    if (["hit", "media_return", "end"].includes(row.event)) {
      const serial = /^Some\((\d+)\)$/.exec(row.serial)?.[1];
      if (serial) linked.add(serial);
    }
  }
  // Different threads can reserve rows before sampling the clock. Stable
  // ordering keeps a read and its subsequent release in the same microsecond.
  const events = rows.filter(row => row.event === "lease").sort((a, b) => Number(a.us) - Number(b.us));
  for (const [index, row] of events.entries()) {
    const t = Number(row.us);
    if (!/^\d+$/.test(row.serial) || !Number.isSafeInteger(t) || t < 0) return null;
    const state = resources.get(row.serial) ?? { release: -1, tail: 0, openPins: 0 };
    resources.set(row.serial, state);
    // A write can finish after the last reader or after the trace ends.
    // Never infer a write from registration, a consumer hit or a release.
    if (row.action?.startsWith("Cache")) {
      if (state.cacheOutcome) return null;
      state.cacheOutcome = true;
      if (row.action === "CacheWriteFailed") cacheWrites.failed++;
      else if (row.action === "CacheWriteSkipped") cacheWrites.skipped++;
      else {
        const match = /^CacheWritten\((\d+)\)$/.exec(row.action);
        if (!match) return null;
        state.written = true;
        cacheWrites.completed++;
        cacheWrites.bytes = (cacheWrites.bytes ?? 0) + Number(match[1]);
        if (!Number.isSafeInteger(cacheWrites.bytes)) return null;
      }
    } else if (row.action === "Released" || row.action === "Renewed" || row.action === "Refreshed") {
      state.release = row.action === "Released" ? index : -1;
      state.tail = 0;
    } else {
      const match = /^(Published|Read|Unpinned)\((\d+)\)$/.exec(row.action);
      if (!match) return null;
      const [, action, token] = match;
      if (ended.has(token)) return null;
      const pin = pins.get(token);
      if (action === "Unpinned") {
        ended.add(token);
        // The probe can start with existing pins in the shared registry.
        if (!pin) { unmatchedEnds++; continue; }
        if (pin.state !== state) return null;
        pins.delete(token);
        state.openPins--;
        state.unpinned = t;
        if (pin.read && pin.start < state.release) {
          state.tail = Math.max(state.tail, t - Number(events[state.release].us));
        }
      } else {
        if (pin) return null;
        if (action === "Read") reads++;
        else publications++;
        state.openPins++;
        pins.set(token, { state, start: index, read: action === "Read" });
      }
    }
  }
  const tails = [];
  let released = 0, linkedResources = 0;
  for (const [serial, state] of resources) {
    if (linked.has(serial)) linkedResources++;
    details?.set(serial, {
      serial, openPins: state.openPins, unpinned: state.openPins === 0 ? state.unpinned : undefined,
      released: quantity(events[state.release]?.us), written: state.written,
    });
    if (state.release < 0) continue;
    released++;
    if (state.tail > 0) tails.push(state.tail);
  }
  return { resources: resources.size, linkedResources, publications, reads, released,
    cacheWrites: cacheWrites.completed || cacheWrites.failed || cacheWrites.skipped ? cacheWrites : null,
    unmatchedEnds, openPins: pins.size, readTailAfterReleaseUs: distribution(tails) };
}

// Only use these keys in-process. The report must never contain request IDs.
export function nativeZoomSessions(lines) {
  const rows = previewRows(lines);
  const footer = rows.filter(row => row.dropped !== undefined);
  if (footer.length !== 1 || footer[0].dropped !== "0" || rows.some(row => row.malformed)) {
    return { heif: new Map(), full: new Map(), preview: new Map() };
  }
  return { heif: heifSessions(rows), ...imageRequests(rows) };
}

function reusedJpeg(jobs, job, descriptor) {
  // A cancelled native call can supply a different job's terminal
  // JPEG. Require an explicit link and the matching published descriptor.
  const { media, end, level } = jobs.get(job);
  const donorJob = end?.reused_raw_job ?? end?.reused_hsp_job;
  const donor = quantity(donorJob);
  const source = jobs.get(donorJob);
  const reused = donor !== undefined && donor !== Number(job)
    && level === "Full" && source?.level === "Full" && source.producer?.cancelled === true
    && end.accepted === "true" && Number.isSafeInteger(optional(end.serial))
    && descriptor?.serial === end.serial;
  // RAW develops after an Interim. HSP decodes in the first media call.
  // Neither link is reliable if both appear on the same end event.
  const reusedRaw = reused && end.reused_hsp_job === undefined
    && Number.isSafeInteger(optional(source.end.first_decode_us));
  const reusedHsp = reused && end.reused_raw_job === undefined
    && source.end.first_decode_us === undefined && source.end.accepted === "false"
    && source.media?.outcome === "cancelled" && source.producer.startToDecodeUs !== null
    && quantity(source.media.us) <= quantity(source.end.us)
    && media?.outcome === "ok" && media.decode_us === "None" && media.serial === end.serial;
  if (reusedRaw) return { reusedRawJob: donor };
  if (reusedHsp) return { reusedHspJob: donor };
}

// A distant RAW can become the nearest neighbor before the first
// development returns. Resolve only after both jobs have been indexed.
function neighborHandoffs(producers, jobs) {
  for (const entries of producers.values()) {
    for (const entry of entries) {
      const job = String(entry.job);
      const { end, media } = jobs.get(job);
      if (!end?.reused_raw_job || end.cancelled !== "false" || end.first_decode_us !== "None") continue;
      const source = jobs.get(end.reused_raw_job);
      if (source?.producer?.origin !== "neighbor" || !Number.isSafeInteger(source.producer.interimToDecodeUs) ||
          !(entry.started <= quantity(source.end.us)) || media?.decode_us !== "None" ||
          media.serial === end.serial) continue;
      const reuse = reusedJpeg(jobs, job, end);
      if (reuse) entry.reusedRawJob = reuse.reusedRawJob;
    }
  }
}

// Only the first, unshared read of a freshly published terminal descriptor
// identifies this producer's consumer. A subsequent hit can use the same
// serial with a different pin. FileRead timestamps the observed cancellation.
function cancelledNeighborReads(rows, byJob) {
  const result = new Map();
  const files = rows.filter(row => row.event === "file_read");
  const cancelled = files.filter(row => row.outcome === "Cancelled");
  if (!cancelled.length) return result;
  const byToken = Map.groupBy(files, row => row.token);
  const bySerial = Map.groupBy(rows.filter(row => row.serial),
    row => /^Some\((\d+)\)$/.exec(row.serial)?.[1] ?? row.serial);
  for (const file of cancelled) {
    const { serial, token } = file;
    if (!isU64(serial) || !isU64(token) || byToken.get(token).length !== 1) continue;
    const events = bySerial.get(serial);
    const only = match => {
      const found = events.filter(match);
      return found.length === 1 ? found[0] : undefined;
    };
    const media = only(row => row.event === "media_return");
    const end = only(row => row.event === "end");
    if (!end || end.accepted !== "true" || end.cancelled !== "false" || end.consumers !== "1" ||
        end.serial !== `Some(${serial})` || media?.outcome !== "ok" ||
        media.job !== end.job || media.serial !== end.serial) continue;
    const job = byJob.get(end.job);
    if (!job) continue;
    const worker = job.find(row => row.event === "start");
    const pins = events.filter(row => row.event === "lease");
    const published = only(row => row.event === "lease" && row.action.startsWith("Published("));
    const read = pins.find(row => row.action === `Read(${token})`);
    const returned = pins.find(row => row.action === `Unpinned(${token})`);
    const times = [worker, published, media, end, read, file, returned].map(row => quantity(row?.us));
    if (!times.every((us, i) => us !== undefined && (!i || times[i - 1] <= us))) continue;
    const [started, observed, unpinned] = times.slice(-3);
    const bytes = quantity(file.bytes), elapsed = quantity(file.elapsed_us);
    const copiedBytes = file.copied_bytes === undefined ? null : quantity(file.copied_bytes);
    if (!(elapsed <= observed - started) || bytes === undefined || (copiedBytes !== null && !(copiedBytes <= bytes))) continue;
    const later = row => quantity(row.us) > unpinned;
    if (pins.some(row => row !== read && (row.action.startsWith("Read(") ||
        row.action === "Refreshed" || row.action === "Renewed") && !later(row)) ||
        events.some(row => row.event === "hit" && !later(row)) ||
        job.some(row => row.event === "join_pending" || row.event === "join_active" ||
          (row.event === "hit" && !later(row)))) continue;
    result.set(end, { started, observed, unpinned, bytes, copiedBytes });
  }
  return result;
}

// Correlate an ordinary image consumer with its producer, which may have
// started on behalf of an earlier selection. Never charge that producer's
// queue or decode time to a cache hit or to the joining consumer.
function imageRequests(rows) {
  const full = new Map(), preview = new Map();
  const leases = new Map();
  const leaseStats = leaseSummary(rows, leases);
  const writesTracked = leaseStats !== null;
  const byJob = Map.groupBy(rows.filter(row => row.job), row => row.job);
  const cancelledReads = leaseStats?.unmatchedEnds === 0 ? cancelledNeighborReads(rows, byJob) : undefined;
  const byId = Map.groupBy(rows.filter(row => row.id && row.id !== "other"), row => row.id);
  const one = entries => entries?.length === 1 ? entries[0] : undefined;
  const request = id => one(byId.get(id)?.filter(row => row.event === "request"));
  const admissionFor = events => one(events.filter(row =>
    ["enqueue", "hit", "join_active", "join_pending"].includes(row.event)));
  const elapsed = (start, end) => {
    const a = Number(start), b = Number(end);
    return Number.isSafeInteger(a) && a >= 0 && Number.isSafeInteger(b) && b >= a ? b - a : null;
  };
  const jobs = new Map();
  const neighbors = new Map();
  const neighborProducers = new Map();
  const resourceFor = row => leases.get(/^Some\((\d+)\)$/.exec(row?.serial)?.[1]);
  const neighborLease = row => {
    const held = resourceFor(row);
    return held && isU64(held.serial) && leaseStats?.unmatchedEnds === 0 ? held : null;
  };
  for (const [job, events] of byJob) {
    if (quantity(job) === undefined) continue;
    const stages = Map.groupBy(events, row => row.event);
    const enqueue = one(stages.get("enqueue"));
    const start = one(stages.get("start"));
    const media = one(stages.get("media_return"));
    const end = one(stages.get("end"));
    if (["enqueue", "start", "media_return", "end"].some(stage => stages.get(stage)?.length > 1)
      || (start && !["Preview", "Full"].includes(start.level))) continue;
    const fromStart = value => {
      const timestamp = optional(value);
      return elapsed(timestamp, media?.us) === null ? null : elapsed(start?.us, timestamp);
    };
    const consumer = enqueue && request(enqueue.id);
    const producer = enqueue && start ? {
      origin: origin(consumer),
      queueUs: elapsed(enqueue.queued_us, start.us),
      startToSourceUs: fromStart(media?.source_us),
      startToDecodeUs: fromStart(media?.decode_us),
      ...(end?.first_decode_us !== undefined ?
        { interimToDecodeUs: interimToDecodeUs(Number(start.us), media, end) } : {}),
      ...tiffTimings(start, end),
      ...rawPermitTimings(start, end),
      mediaUs: elapsed(start.us, media?.us),
      workerUs: elapsed(start.us, end?.us),
      ...(end?.cancelled === "true" && end.cancelled_us !== undefined ?
        { cancelToEndUs: elapsed(optional(end.cancelled_us), end.us) } : {}),
      cancelled: end?.cancelled === "true" ? true : end?.cancelled === "false" ? false : null,
    } : null;
    jobs.set(job, { producer, media, end, level: start?.level });
    if (start?.level === "Full" && producer?.origin === "neighbor") {
      neighbors.set(Number(job), {
        workerUs: producer.workerUs, cancelled: producer.cancelled,
        readBytes: optional(media?.read_bytes),
        written: resourceFor(media)?.written || resourceFor(end)?.written,
      });
      // Only the original GPUI enqueue owns a producer. A hit or join
      // on the same job must not move that work to another selection.
      const owner = /^neighbor-(\d+)-(\d+)-(\d+)$/.exec(enqueue.id);
      if (!owner || consumer.level !== "Full" || consumer.priority !== "Preload" ||
          admissionFor(byId.get(enqueue.id)) !== enqueue) continue;
      const [selection, rank, generation] = owner.slice(1).map(quantity);
      const requested = quantity(consumer.us), queued = quantity(enqueue.queued_us);
      const started = quantity(start.us), finished = quantity(end?.us);
      if (!selection || rank === undefined || generation === undefined ||
          !(requested <= queued && queued <= started) || (end && !(started <= finished))) continue;
      const cancelled = producer.cancelled ? optional(end.cancelled_us) : undefined;
      const firstResource = media?.serial !== end?.serial && neighborLease(media);
      const cancelledRead = cancelledReads?.get(end);
      const entries = neighborProducers.get(selection) ?? [];
      entries.push({ job: Number(job), rank, generation, requested, queued, started, finished,
        ...(cancelledRead && { cancelledRead }),
        ...(producer.rawPermit && { rawPermit: producer.rawPermit }),
        ...consumerWithdrawal(byId.get(enqueue.id)),
        cancelled: producer.cancelled, cancelledUs: requested <= cancelled && cancelled <= finished ? cancelled : null,
        resource: neighborLease(end), ...(firstResource && { firstResource }) });
      neighborProducers.set(selection, entries);
    }
  }
  for (const [id, events] of byId) {
    const consumer = request(id);
    if (consumer?.priority !== "Loupe" || !["Preview", "Full"].includes(consumer.level)) continue;
    const admission = admissionFor(events);
    if (!admission || !jobs.has(admission.job)) continue;
    const { producer, media, end, level } = jobs.get(admission.job);
    if (level && consumer.level !== level) continue;
    // A later hit can have a different resource from the original producer.
    // Only follow the observed descriptor. An Interim may be replaced again.
    const descriptor = admission.event === "hit" ? admission : end;
    const lifetime = resource => resource ? {
      openPins: resource.openPins,
      requestToLastUnpinUs: elapsed(consumer.us, resource.unpinned),
      requestToLastReleaseUs: elapsed(consumer.us, resource.released),
    } : null;
    const requests = consumer.level === "Full" ? full : preview;
    requests.set(id, {
      job: Number(admission.job), admission: admission.event,
      ...consumerWithdrawal(events),
      ...reusedJpeg(jobs, admission.job, descriptor),
      admissionUs: elapsed(consumer.us, admission.queued_us ?? admission.us),
      resource: lifetime(resourceFor(descriptor)),
      // Only the original consumer is known to have requested both stages.
      ...(admission.event === "enqueue" && resourceFor(media) && resourceFor(end) &&
        media.serial !== end.serial ? { firstResource: lifetime(resourceFor(media)) } : {}),
      producer,
    });
  }
  neighborHandoffs(neighborProducers, jobs);
  return { full, preview, neighbors, writesTracked, ...(neighborProducers.size && { neighborProducers }) };
}

// Compare the first three seconds with the same run through the final
// selection and worker return. Never charge all of a crossing job to
// the window it started in. Concurrent workers each contribute time.
function loupeWork(rows, spans) {
  const entries = new Map(), leaves = new Map();
  for (const row of rows) {
    if (row.malformed || row.event === "shutdown_timeout") return;
    if (row.event !== "loupe_stage") continue;
    const stamps = row.stage === "Selected" ? entries : row.stage === "SelectionEnded" ? leaves : null;
    if (!stamps) continue;
    const us = quantity(row.us);
    if (us === undefined || !/^full-\d+$/.test(row.id) || stamps.has(row.id)) return;
    stamps.set(row.id, us);
  }
  if (!entries.size || entries.size !== leaves.size) return;
  const begin = Math.min(...entries.values());
  const cut = begin + 3_000_000;
  const selectionEnd = Math.max(...leaves.values());
  if (selectionEnd <= begin || !Number.isSafeInteger(cut)) return;
  for (const [id, selected] of entries) {
    if (!leaves.has(id) || leaves.get(id) < selected) return;
  }
  const first3s = {
    spanUs: cut - begin, workerUs: 0, busyUs: 0, parallelUs: 0,
    cancelledWorkerUs: 0, completed: 0, inFlight: 0,
  };
  const throughDrain = { ...first3s };
  let finish = selectionEnd;
  const edges = [];
  const seen = new Set();
  for (const [start, end] of spans) {
    const key = producerKey(start), a = quantity(start.us), b = quantity(end.us);
    if (start.event === "session_start" ? (!start.id || start.id === "other") : !isU64(start.job)) return;
    if (seen.has(key) || a === undefined || b === undefined || a > b ||
        !["true", "false"].includes(end.cancelled)) return;
    seen.add(key);
    if (b < begin) continue;
    finish = Math.max(finish, b);
    const from = Math.max(begin, a);
    if (from < b) edges.push({ us: from, delta: 1 }, { us: b, delta: -1 });
    const elapsed = b - from, clipped = Math.max(0, Math.min(b, cut) - from);
    throughDrain.workerUs += elapsed;
    first3s.workerUs += clipped;
    if (end.cancelled === "true") {
      throughDrain.cancelledWorkerUs += elapsed;
      first3s.cancelledWorkerUs += clipped;
    }
    throughDrain.completed++;
    if (b <= cut) first3s.completed++;
    else if (a <= cut) first3s.inFlight++;
  }
  if (!Number.isSafeInteger(throughDrain.workerUs)) return;
  // Integrate wall time once per interval. Three workers sharing the same
  // millisecond contribute one busy and one parallel millisecond.
  let active = 0, previous = begin;
  for (const { us, delta } of edges.sort((a, b) => a.us - b.us)) {
    if (active > 0) {
      const elapsed = us - previous;
      const clipped = Math.max(0, Math.min(us, cut) - previous);
      throughDrain.busyUs += elapsed;
      first3s.busyUs += clipped;
      if (active > 1) {
        throughDrain.parallelUs += elapsed;
        first3s.parallelUs += clipped;
      }
    }
    active += delta;
    previous = us;
  }
  throughDrain.spanUs = finish - begin;
  // A late worker return cannot extend the observed selection window.
  if (selectionEnd < cut) return { selectionSpanUs: selectionEnd - begin, throughDrain };
  return { first3s, throughDrain };
}

// Optional per-request index stays out of the printable summary. Null
// distinguishes a known consumer without its own start from another run.
export function summarizeTrace(lines, thumbnailStarts) {
  const peopleAnalysisMs = peopleTimings(lines);
  const rows = previewRows(lines);
  if (!rows.length && peopleAnalysisMs) return { peopleAnalysisMs };
  if (!rows.length) throw new Error("Missing preview trace");
  const footer = rows.filter(row => row.dropped !== undefined);
  if (footer.length > 1) throw new Error("Expected one process per trace");
  const requests = new Map();
  const admissions = new Map();
  const groups = {};
  const active = new Map();
  const spans = [];
  let slowestThumbnailWorker = null;
  let peak = 0;
  let unmatchedEnds = 0;
  let ambiguous = 0;
  function group(request) {
    const key = origin(request);
    return groups[key] ??= { requests: 0, hits: 0, joins: 0, activeJoins: 0, pendingJoins: 0,
      starts: 0, sessions: 0, ends: 0, cancelled: 0, readSamples: 0, readBytes: 0,
      startPriorities: null, mediaOutcomes: null, workerResults: null,
      queueWaitUs: [], mediaCallUs: [], tailsUs: [], workerUs: [],
      startToSourceUs: [], startToDecodeUs: [], sourceToDecodeUs: [], interimToDecodeUs: [],
      consumersAtEnd: [], decodeMs: [], decodeGateWaitMs: [] };
  }
  // Enqueue logging happens after unlocking. A worker can log its start first.
  for (const row of rows) {
    if (row.event === "request" || row.event === "heif_request") {
      if (row.level === "Thumbnail") thumbnailStarts?.set(row.id, null);
      const first = requests.get(row.id);
      // HEIF artifact fallback goes through preview admission with the same ID.
      if (row.id !== "other" && first?.event === "heif_request" && row.event === "request") {
        requests.set(row.id, { ...row, purpose: first.purpose });
        continue;
      }
      group(row).requests++;
      if (requests.has(row.id)) {
        requests.set(row.id, null);
        ambiguous++;
      } else requests.set(row.id, row);
    }
    if (row.event === "enqueue" || row.event === "session_enqueue") {
      const key = producerKey(row);
      if (admissions.has(key)) {
        admissions.set(key, null);
        ambiguous++;
      } else admissions.set(key, row);
    }
  }
  for (const row of rows) {
    const session = row.event?.startsWith("session_");
    const key = producerKey(row);
    const admission = admissions.get(key);
    const request = requests.get(row.id ?? admission?.id);
    switch (row.event) {
      case "hit": group(request).hits++; break;
      case "join_active":
      case "join_pending": {
        const stats = group(request);
        stats.joins++;
        if (row.event === "join_active") stats.activeJoins++;
        else stats.pendingJoins++;
        break;
      }
      case "session_start":
      case "start": {
        const stats = group(request);
        stats.starts++;
        if (session) stats.sessions++;
        // Production tier can change after admission. Native sessions do not
        // report one, so never substitute the original consumer's priority.
        const startPriority = ["Loupe", "Visible", "Nearby", "Preload"].includes(row.priority) ? row.priority : null;
        if (startPriority) {
          const counts = stats.startPriorities ??= {};
          counts[startPriority] = (counts[startPriority] ?? 0) + 1;
        }
        const started = Number(row.us);
        const queueWaitUs = recordInterval(stats.queueWaitUs, Number(admission?.queued_us), started);
        const duplicate = active.has(key);
        if (duplicate) ambiguous++;
        const thumbnail = !session && !duplicate && row.level === "Thumbnail" && /^\d{1,20}$/.test(row.job)
          ? { job: row.job, origin: origin(request), startPriority, queueWaitUs,
              mediaCallUs: null, decodeGateWaitMs: null } : null;
        if (thumbnailStarts && thumbnail && request && admission && Number.isSafeInteger(started)) {
          if (thumbnailStarts.get(admission.id)) throw new Error("Ambiguous thumbnail producer");
          // The media return below fills in the gate and call times in place.
          thumbnailStarts.set(admission.id, { started, thumbnail });
        }
        active.set(key, { stats, started, thumbnail, start: row });
        peak = Math.max(peak, active.size);
        break;
      }
      case "media_return": {
        // The initial media call does not include any later Interim upgrade.
        const stats = group(request);
        if (mediaOutcomes.has(row.outcome)) {
          const counts = stats.mediaOutcomes ??= {};
          counts[row.outcome] = (counts[row.outcome] ?? 0) + 1;
        }
        const producer = active.get(key);
        const mediaCallUs = recordInterval(stats.mediaCallUs, producer?.started, Number(row.us));
        // An original can be passed through without decoding. A derivative
        // can start from an encoded cache entry without opening the source.
        if (mediaCallUs !== null) {
          producer.media = producer.media === undefined ? row : null;
          const source = optional(row.source_us);
          const decode = optional(row.decode_us);
          const inside = t => Number.isSafeInteger(t) && t >= producer.started && t <= Number(row.us);
          if (inside(source)) stats.startToSourceUs.push(source - producer.started);
          if (inside(decode)) stats.startToDecodeUs.push(decode - producer.started);
          if (inside(source) && inside(decode)) recordInterval(stats.sourceToDecodeUs, source, decode);
        }
        const bytes = optional(row.read_bytes);
        const decode = optional(row.decode_ms);
        const wait = optional(row.wait_ms);
        if (producer?.thumbnail) {
          producer.thumbnail.mediaCallUs = mediaCallUs;
          producer.thumbnail.decodeGateWaitMs = wait ?? null;
        }
        if (decode !== undefined) stats.decodeMs.push(decode);
        if (wait !== undefined) stats.decodeGateWaitMs.push(wait);
        if (bytes !== undefined) {
          stats.readSamples++;
          stats.readBytes += bytes;
        }
        break;
      }
      case "session_end":
      case "end": {
        const producer = active.get(key);
        if (!producer) { unmatchedEnds++; break; }
        active.delete(key);
        spans.push([producer.start, row]);
        const { stats, started, thumbnail } = producer;
        stats.ends++;
        if (!session && (row.accepted === "true" || row.accepted === "false")) {
          const counts = stats.workerResults ??= { accepted: 0, rejected: 0 };
          if (row.accepted === "true") counts.accepted++;
          else counts.rejected++;
        }
        const workerUs = recordInterval(stats.workerUs, started, Number(row.us));
        const upgradeWait = interimToDecodeUs(started, producer.media, row);
        if (upgradeWait !== null) stats.interimToDecodeUs.push(upgradeWait);
        // Waiters remaining after cancellation or restart, not delivered images.
        if (!session && /^\d+$/.test(row.consumers)) stats.consumersAtEnd.push(Number(row.consumers));
        if (row.cancelled === "true") stats.cancelled++;
        const tail = optional(row.tail_us);
        if (tail !== undefined) stats.tailsUs.push(tail);
        // The Core worker interval excludes admission and the host's delivery
        // after completion. It cannot measure GPUI's entire in-flight slot.
        if (thumbnail && workerUs !== null && workerUs > (slowestThumbnailWorker?.workerUs ?? -1)) {
          const cancelled = row.cancelled === "true" ? true : row.cancelled === "false" ? false : null;
          slowestThumbnailWorker = { ...thumbnail, workerUs, cancelled, tailUs: tail ?? null };
        }
        break;
      }
    }
  }
  if (footer[0]?.dropped === "0" && !footer[0].malformed) partialTiffWrites(rows, requests, admissions, group);
  for (const stats of Object.values(groups)) {
    if (stats.tiffPartialWrites && !Object.values(stats.tiffPartialWrites).every(Number.isSafeInteger)) {
      delete stats.tiffPartialWrites;
    }
    for (const field of ["queueWaitUs", "mediaCallUs", "tailsUs", "workerUs", "consumersAtEnd",
      "startToSourceUs", "startToDecodeUs", "sourceToDecodeUs", "interimToDecodeUs", "decodeMs", "decodeGateWaitMs"]) {
      stats[field] = distribution(stats[field]);
    }
    if (!stats.readSamples) stats.readBytes = null;
  }
  const dropped = footer.length ? Number(footer[0].dropped) : null;
  const fullWaits = dropped === 0 && !ambiguous && !unmatchedEnds
    ? selectedFullWaits(rows, requests, admissions) : null;
  const budgets = decodeBudgets(lines);
  const memoryPressure = memoryPressureEvents(lines);
  const work = footer[0]?.dropped === "0" && !ambiguous && !unmatchedEnds && !active.size && loupeWork(rows, spans);
  return { dropped, peak, fullWaits, peopleAnalysisMs, slowestThumbnailWorker,
    ...(budgets && { decodeBudgets: budgets }),
    ...(memoryPressure && { memoryPressure }),
    ...(work && { loupeWork: work }),
    storage: footer[0]?.dropped === "0" && !footer[0].malformed ? storageSummary(rows, admissions) : null,
    leases: dropped === 0 ? leaseSummary(rows) : null,
    heifSessions: dropped === 0 ? Array.from(heifSessions(rows).values(), session => session.timings) : null,
    openAtSnapshot: active.size, unmatchedEnds, ambiguous, groups };
}

export function summarizeReport(input) {
  if (!input.trimStart().startsWith("{")) return [summarizeTrace(input.split(/\r?\n/))];
  const report = JSON.parse(input);
  return (report.samples ?? [report]).map(sample => summarizeTrace(sample.trace ?? []));
}

if (import.meta.main) {
  if (!process.argv[2]) throw new Error("Pass GPUI JSON or WebView stderr logs");
  for (const file of process.argv.slice(2)) {
    for (const summary of summarizeReport(readFileSync(file, "utf8"))) console.log(JSON.stringify(summary));
  }
}
