// Re-read one set of comparable WebView sessions without launching the app.
import { existsSync, readFileSync } from "node:fs";
import { extname } from "node:path";
import { panMoves, zoomImageErrors, zoomSamples } from "./perf-e2e.mjs";
import { distribution, nativeHeifSessions } from "./preview-work.mjs";
import smoke from "./zoom-smoke.json" with { type: "json" };

function summarize(rows) {
  const metrics = ["focus", "visible", "full"];
  if ("corner" in rows[0]) metrics.push(...panMoves);
  return {
    count: rows.length,
    focusReady: rows.filter(row => row.focusReady).length,
    fullReady: rows.filter(row => row.fullReady).length,
    responseWithBase: distribution(rows.filter(row => row.base).map(row => row.response)),
    responseWithoutBase: distribution(rows.filter(row => !row.base).map(row => row.response)),
    ...Object.fromEntries(metrics.map(key => [key, distribution(rows.map(row => row[key]))])),
  };
}

function interval(start, end) {
  return Number.isFinite(start) && start >= 0 && Number.isFinite(end) && end >= start ? end - start : null;
}

// A retained canvas can predate selection, and a preload can use the same
// path as a new request. Match the actual drawn pixels, never the file name.
function tileTimings(marks, nativeLines) {
  const native = nativeHeifSessions(nativeLines);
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
      },
    });
  }
  return result;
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
    if (!["loupe-pan", "loupe-early"].includes(mode) || current !== mode
      || report.scenario !== scenario || report.userAgent !== userAgent) {
      throw new Error(label + ": incompatible mode, scenario or WebView");
    }
    if (!generatedAt || dates.has(generatedAt)) throw new Error(label + ": missing or duplicate session timestamp");
    dates.add(generatedAt);
    const errors = zoomImageErrors(marks, files);
    const tiles = tileTimings(marks, report.nativeLines ?? []);
    const samples = zoomSamples(marks, files, mode === "loupe-pan").map(({ file, ...sample }, i) =>
      ({ selection: i + 1, format: extname(file).slice(1).toUpperCase(), ...sample, tiles: tiles.get(i + 1) ?? null }));
    return { generatedAt, errors, summary: summarize(samples), samples };
  });
  const rows = sessions.flatMap(session => session.samples);
  const group = key => Object.fromEntries(
    Array.from(Map.groupBy(rows, key), ([name, subset]) => [name, summarize(subset)]));
  const errorCount = sessions.reduce((count, session) => count + session.errors.length, 0);
  return { scenario, mode, errorCount, sessions, total: summarize(rows), byDelay: group(row => row.delay),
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
  if (result.errorCount) {
    console.error(`${result.errorCount} image delivery error(s), see sessions[].errors`);
    process.exitCode = 1;
  }
}
