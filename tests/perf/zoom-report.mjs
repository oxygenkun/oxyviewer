// Re-read one set of comparable WebView sessions without launching the app.
import { existsSync, readFileSync } from "node:fs";
import { extname } from "node:path";
import { panMoves, zoomImageErrors, zoomSamples } from "./perf-e2e.mjs";
import { distribution, nativeZoomSessions, zoomReadiness, zoomResponses } from "./preview-work.mjs";
import smoke from "./zoom-smoke.json" with { type: "json" };

function summarize(rows) {
  const metrics = ["selectedToInputMs", "dispatchMs", "firstFrameMs", "afterFirstFrameMs", "focus", "visible", "full"];
  if ("corner" in rows[0]) metrics.push(...panMoves);
  const focusReady = rows.filter(row => row.focusReady).length;
  const fullReady = rows.filter(row => row.fullReady).length;
  return {
    count: rows.length,
    focusReady, focusReadyRate: focusReady / rows.length,
    fullReady, fullReadyRate: fullReady / rows.length,
    ...zoomResponses(rows),
    ...Object.fromEntries(metrics.map(key => [key, distribution(rows.map(row => row[key]).filter(Number.isFinite))])),
  };
}

function interval(start, end) {
  return Number.isFinite(start) && start >= 0 && Number.isFinite(end) && end >= start ? end - start : null;
}

// A selection can issue multiple requests, or paint without submitting one.
// Keep late results with their original visit, even across A → B → A.
function fullTimings(marks, native) {
  const selections = new Map();
  const viewports = new Map();
  const inputs = new Map();
  for (const m of marks) {
    const { name, detail } = m;
    if (name === "zoom:select" && detail?.tracksFullRequest === true) selections.set(detail.selection, []);
    if (name === "zoom:viewport") viewports.set(detail.selection, m);
    if (name === "zoom:input") inputs.set(detail.selection, m.t);
  }
  if (!selections.size) return selections;
  const requests = Map.groupBy(marks.filter(m => m.name.startsWith("preview:") && m.detail?.requestId),
    m => m.detail.requestId);
  for (const [id, events] of requests) {
    const queued = events.filter(m => m.name === "preview:queued");
    const results = events.filter(m => m.name === "preview:result");
    const cancels = events.filter(m => m.name === "preview:cancel");
    for (const { detail: { selection, level, priority }, t } of queued) {
      if (level !== "full" || priority !== "loupe" || !selections.has(selection)) continue;
      const list = selections.get(selection);
      if (queued.length !== 1 || results.length > 1 || cancels.length > 1
        || [...results, ...cancels].some(m => m.detail.selection !== selection)) {
        list.push(null);
        continue;
      }
      const result = results[0];
      const revision = result?.detail.validAt;
      const viewport = viewports.get(selection);
      const matches = Number.isSafeInteger(revision) && revision === viewport?.detail.fullValidAt
        && result.detail.satisfaction === "satisfied";
      const input = inputs.get(selection);
      const core = native.get(id);
      list.push({
        queuedToResultMs: interval(t, result?.t),
        queuedToCancelMs: interval(t, cancels[0]?.t),
        interim: result?.detail.satisfaction === "interim" ? true : result?.detail.satisfaction === "satisfied" ? false : null,
        resultBeforeInputMs: interval(result?.t, input),
        inputToResultMs: interval(input, result?.t),
        resultToFullFrameMs: matches ? interval(result.t, viewport.t) : null,
        native: core && (!result || revision === core.job) ? core : null,
      });
    }
  }
  return selections;
}

// Count producers once per process, including work cancelled after publication.
// A missing matching frame is not proof the work was wasted.
function neighborCoverage(native, samples) {
  const requests = samples.flatMap(sample => sample.fullRequests ?? []);
  if (!requests.some(row => row?.native && row.queuedToResultMs !== null)) return null;
  const shown = new Set();
  for (const row of requests) {
    if (!row?.native || row.resultToFullFrameMs === null) continue;
    shown.add(row.native.job);
    if (row.native.reusedRawJob !== undefined) shown.add(row.native.reusedRawJob);
    if (row.native.reusedHspJob !== undefined) shown.add(row.native.reusedHspJob);
  }
  const groups = Map.groupBy(native.neighbors, ([job]) => shown.has(job));
  const summarizeJobs = confirmed => {
    const jobs = (groups.get(confirmed) ?? []).map(([, job]) => job);
    const bytes = jobs.map(job => job.readBytes).filter(Number.isSafeInteger);
    return {
      starts: jobs.length,
      cancelled: jobs.filter(job => job.cancelled).length,
      written: native.writesTracked ? jobs.filter(job => job.written).length : null,
      workerUs: distribution(jobs.map(job => job.workerUs).filter(Number.isFinite)),
      readSamples: bytes.length,
      readBytes: bytes.length ? bytes.reduce((total, size) => total + size, 0) : null,
    };
  };
  return { confirmed: summarizeJobs(true), unconfirmed: summarizeJobs(false) };
}

// A retained canvas can predate selection, and a preload can use the same
// path as a new request. Match the actual drawn pixels, never the file name.
function tileTimings(marks, native) {
  const requests = Map.groupBy(marks.filter(m => m.name.startsWith("heif:")), m => m.detail?.generation);
  const selections = Map.groupBy(marks.filter(m => m.name.startsWith("zoom:")), m => m.detail?.selection);
  const result = new Map();
  for (const [selection, events] of selections) {
    const focus = events.find(m => m.name === "zoom:focus");
    const visible = events.find(m => m.name === "zoom:visible");
    const generation = focus?.detail?.generation;
    if (!Number.isSafeInteger(generation) || generation <= 0 || generation !== visible?.detail?.generation ||
        focus.detail.source !== "tiles" || visible.detail.source !== "tiles") continue;
    const stages = Map.groupBy(requests.get(generation) ?? [], m => m.name.slice(5));
    const one = name => stages.get(name)?.length === 1 ? stages.get(name)[0] : undefined;
    const request = one("decode-requested");
    const id = request?.detail.requestId;
    if (!id || id !== one("decode-session")?.detail.requestId) continue;
    const input = events.find(m => m.name === "zoom:input")?.t;
    const ready = one("first-tile-ready")?.t;
    const drawn = one("first-tile-drawn")?.t;
    const end = one("all-tiles-painted")?.t;
    const core = native.get(id);
    const timing = core?.generation === String(generation) ? core.timings : null;
    const focusAt = focus.detail.drawnAt;
    const visibleAt = visible.detail.drawnAt;
    result.set(selection, {
      generation,
      listenToRequestMs: interval(one("listen-start")?.t, request.t),
      requestToSessionMs: interval(request.t, one("session-ready")?.t),
      requestToFirstBaseMs: interval(request.t, stages.get("base-painted")?.[0].t),
      requestToFirstTileMs: interval(request.t, ready),
      firstTileToDrawMs: interval(ready, drawn),
      focusDrawToFrameMs: interval(focusAt, focus.t),
      visibleDrawToFrameMs: interval(visibleAt, visible.t),
      focusDrawnBeforeInput: Number.isFinite(input) && Number.isFinite(focusAt) && focusAt !== input
        ? focusAt < input : null,
      backendToFullFrameMs: interval(one("backend-complete")?.t, end),
      fullFrameToCleanupMs: interval(end, one("cleanup")?.t),
      native: timing && {
        attempts: timing.attempts, gateWaitMs: timing.gateWaitMs, decodeMs: timing.decodeMs,
        publishMs: timing.publishMs, startToAttemptMs: timing.startToAttemptMs,
        attemptToFirstTileMs: timing.attemptToFirstTileMs, cancelled: timing.cancelled,
        ...(core.requestToCancelMs !== undefined && { requestToCancelMs: core.requestToCancelMs,
          cancelToEndMs: core.cancelToEndMs }),
        ...(timing.withdrawal && { withdrawal: timing.withdrawal }),
        ...(timing.tileStore && { tileStore: timing.tileStore }),
      },
    });
  }
  return result;
}

// The mixed probe leaves the loupe after photo four. Match the video by
// session and require its release before photo five. A poll is evidence of
// playback progress, not a timestamp for frame presentation.
function mixedTimings(marks, mode, count) {
  if (count !== 30) throw new Error("Expected 30 mixed browse photos");
  const progress = marks.filter(m => m.name === "mixed:progress");
  const stages = ["start", "before-video", "after-video", "after-zoom"];
  if (progress.length < stages.length || progress.some(({ detail: d }, i) =>
    d?.stage !== (stages[i] ?? "draining") || d.failed !== 0 || d.cancelled !== false ||
    !Number.isSafeInteger(d.processed) || d.processed < 0 ||
    [d.stale, d.indexing, d.running].some(flag => typeof flag !== "boolean"))) throw new Error("Invalid mixed scan progress");
  const last = progress.at(-1).detail;
  if (mode === "mixed-browse" && (last.stale !== false || last.indexing !== false ||
    last.running !== false || !last.processed)) throw new Error("Mixed workload did not drain");

  const one = (name, selection) => {
    const matches = marks.filter(m => m.name === name && (!selection || m.detail?.selection === selection));
    if (matches.length !== 1) throw new Error("Expected one " + name);
    return matches[0];
  };
  const open = one("mixed:video");
  const closed = one("video:closed");
  const polls = marks.filter(m => m.name === "video:poll");
  const id = polls[0]?.detail?.id;
  if (!Number.isSafeInteger(id) || closed.detail?.assetName !== "playback.y4m" ||
    polls.some(({ detail: d }) => d?.id !== id || d.name !== closed.detail.assetName ||
      d.muted !== true || d.ended !== false || typeof d.paused !== "boolean" || !Number.isFinite(d.positionMs))) {
    throw new Error("Invalid mixed video session");
  }
  const playing = polls.find(({ detail: d }) => !d.paused && d.positionMs >= 150 && d.positionMs < 2000);
  const pauses = polls.filter(({ detail: d }) => d.paused && d.positionMs < 2500);
  const target = polls.find(({ detail: d }) => d.paused && Math.abs(d.positionMs - 3000) < 100);
  const resumed = polls.find(({ detail: d }) => !d.paused && d.positionMs >= 3150);
  const releases = marks.filter(m => m.name === "video:released");
  const matching = releases.filter(m => m.detail?.id === id);
  if (matching.length !== 1) throw new Error("Missing or repeated mixed video release");
  const [release] = matching;
  const timeline = [progress[0], one("zoom:select", 1), one("zoom:viewport", 4), progress[1], open,
    playing, pauses[0], pauses[1], target, resumed, release, closed, progress[2], one("zoom:select", 5),
    one("zoom:viewport", 30), ...progress.slice(3), one("resource:stress-complete"), one("harness:done")];
  let previous = -1;
  for (const mark of timeline) {
    const index = marks.indexOf(mark, previous + 1);
    if (index < 0 || !Number.isFinite(mark.t) || mark.t < (marks[previous]?.t ?? 0)) {
      throw new Error("Invalid mixed video or zoom handoff");
    }
    previous = index;
  }
  return {
    firstProgressPollMs: playing.t - open.t, releaseMs: release.t - open.t,
    otherReleases: releases.length - 1,
    progress: progress.map(({ t, detail: { stage, processed, running, indexing, stale } }) =>
      ({ stage, t, processed, running, indexing, stale })),
  };
}

export function zoomReport(reports) {
  if (!reports.length) throw new Error("Pass one or more WebView zoom reports");
  const { scenario, userAgent } = reports[0];
  const dates = new Set();
  const files = scenario === "zoom-smoke" || scenario === "zoom-pan"
    ? smoke.scenarios["zoom-smoke"].expectedZoomFiles
    : reports[0].marks.filter(m => m.name === "zoom:select").map(m => m.detail.assetName);
  if (!files.length || files.some(file => !file)) throw new Error("Missing photo sequence");
  let mode;
  const sessions = reports.map((report, index) => {
    const { marks, generatedAt } = report;
    const complete = marks.filter(m => m.name === "resource:stress-complete");
    const done = marks.filter(m => m.name === "harness:done");
    const label = "Session " + (index + 1);
    if (done.length !== 1 || done[0].detail?.reason !== "complete" || complete.length !== 1) {
      throw new Error(label + ": incomplete run");
    }
    const current = complete[0].detail?.mode;
    mode ??= current;
    const mixed = mode === "mixed-browse" || mode === "mixed-control";
    if ((!mixed && !["loupe-pan", "loupe-early"].includes(mode)) || current !== mode
      || report.scenario !== scenario || report.userAgent !== userAgent) {
      throw new Error(label + ": incompatible mode, scenario or WebView");
    }
    if (!generatedAt || dates.has(generatedAt)) throw new Error(label + ": missing or duplicate session timestamp");
    dates.add(generatedAt);
    const errors = zoomImageErrors(marks, files);
    const native = nativeZoomSessions(report.nativeLines ?? []);
    const tiles = tileTimings(marks, native.heif);
    const full = fullTimings(marks, native.full);
    const samples = zoomSamples(marks, files, mode === "loupe-pan").map(({ file, ...sample }, i) =>
      ({ selection: i + 1, format: extname(file).slice(1).toUpperCase(), ...sample,
        tiles: tiles.get(i + 1) ?? null, fullRequests: full.get(i + 1) ?? null }));
    return { generatedAt, errors, summary: summarize(samples), samples, neighborFull: neighborCoverage(native, samples),
      ...(mixed && { mixed: mixedTimings(marks, mode, samples.length) }) };
  });
  if (sessions.some(s => s.mixed?.otherReleases !== sessions[0].mixed?.otherReleases)) {
    throw new Error("Incompatible video session counts across mixed runs");
  }
  const rows = sessions.flatMap(session => session.samples);
  const group = key => Object.fromEntries(
    Array.from(Map.groupBy(rows, key), ([name, subset]) => [name, summarize(subset)]));
  const errorCount = sessions.reduce((count, session) => count + session.errors.length, 0);
  return { scenario, mode, errorCount, sessions, total: summarize(rows), byDelay: group(row => row.delay),
    byReadiness: group(zoomReadiness),
    byFormatAndDelay: group(row => row.format + "/" + row.delay) };
}

if (import.meta.main) {
  const reports = process.argv.slice(2).map(file => {
    const stderr = file + ".stderr.log";
    const nativeLines = existsSync(stderr) ? readFileSync(stderr, "utf8").split(/\r?\n/) : [];
    return { ...JSON.parse(readFileSync(file, "utf8")), nativeLines };
  });
  const result = zoomReport(reports);
  console.log(JSON.stringify(result, null, 2));
  if (result.sessions.some(session => session.mixed?.otherReleases)) {
    console.error("Additional video sessions released, see sessions[].mixed.otherReleases");
  }
  if (result.errorCount) {
    console.error(`${result.errorCount} image delivery error(s), see sessions[].errors`);
    process.exitCode = 1;
  }
}
