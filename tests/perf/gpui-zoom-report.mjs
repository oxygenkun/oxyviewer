// One comparable set of saved GPUI zoom runs. Never pool simulated and window frames.
import { readFileSync } from "node:fs";
import { distribution, zoomResponses } from "./preview-work.mjs";

const stages = ["input_ms", "response_proxy_ms", "focus_proxy_ms", "viewport_proxy_ms", "leave_ms"];
const delays = [0, 50, 150, 500];

function offscreenRows(lines) {
  return lines.filter(line => /^(selection|sample|offscreen|offscreen_finished|leases|reads)=/.test(line)).map(line => {
    const row = {};
    for (const token of line.trim().split(/\s+/)) {
      const pair = /^(\w+)=(\S+)$/.exec(token);
      if (!pair || Object.hasOwn(row, pair[1])) throw new Error("Malformed or duplicate GPUI field");
      row[pair[1]] = /^\d+(\.\d+)?$/.test(pair[2]) ? Number(pair[2]) : pair[2];
    }
    return row;
  });
}

// The headless probe deduplicates image IDs within each frame. Never add
// independent maxima, and keep these logical sizes separate from process RSS.
function retainedBytes(measurements) {
  const owners = ["recent", "neighbors", "grid", "photo", "tiles", "interim"];
  const maxima = Object.fromEntries(owners.map(key => [key, 0]));
  let peak = null;
  let frames = 0;
  for (const row of measurements) {
    if (!("offscreen" in row)) continue;
    // Earlier captures omitted some owners. A partial sum would be misleading.
    if (owners.some(key => !(key in row))) return null;
    let total = 0;
    for (const key of owners) {
      const bytes = row[key];
      if (!Number.isSafeInteger(bytes) || bytes < 0) throw new Error("Invalid retained bytes");
      maxima[key] = Math.max(maxima[key], bytes);
      total += bytes;
    }
    frames++;
    if (!peak || total > peak.total) {
      peak = { selection: row.offscreen, total, ...Object.fromEntries(owners.map(key => [key, row[key]])) };
    }
  }
  return peak ? { frames, maxima, peak } : null;
}

function offscreenResources(text, measurements) {
  // Match macOS /usr/bin/time -l only. GNU time reports RSS in KiB.
  const rss = /^\s*(\d+)\s+maximum resident set size\s*$/m.exec(text);
  const cpu = /^\s*([\d.]+) real\s+([\d.]+) user\s+([\d.]+) sys\s*$/m.exec(text);
  return {
    peakRssBytes: rss ? Number(rss[1]) : null,
    seconds: cpu ? { wall: +cpu[1], user: +cpu[2], kernel: +cpu[3] } : null,
    retainedBytes: retainedBytes(measurements),
  };
}

// Join only by the selection ID local to this process. The Core request
// reports an artifact, independently of GPUI reusing decoded preview pixels.
function loupeRequests(trace) {
  const requests = new Map();
  const footers = trace.filter(line => line.startsWith("preview_trace dropped="));
  if (footers.length !== 1 || footers[0] !== "preview_trace dropped=0") return requests;
  for (const line of trace) {
    if (!line.startsWith("preview_trace ")) continue;
    const [, kind, id] = / id=(loupe|full)-(\d+)(?: |$)/.exec(line) ?? [];
    if (!id) continue;
    const event = / event=(\w+)(?: |$)/.exec(line)?.[1];
    const pair = requests.get(id) ?? {};
    if (event === "request" || event === "heif_request") {
      // A HEIF fallback can submit a second request with the same ID.
      const us = Number(/ us=(\d+)(?: |$)/.exec(line)?.[1]);
      pair[kind] = kind in pair || event !== "request" ? null : us;
    } else if (kind === "loupe" && ["enqueue", "hit", "join_active", "join_pending"].includes(event)) {
      pair.outcome = pair.outcome ? "unknown" : event;
    }
    requests.set(id, pair);
  }
  return requests;
}

function selections(measurements, expected, run, trace = []) {
  const events = measurements.filter(row =>
    "leases" in row || "reads" in row || "offscreen_finished" in row ||
    ("selection" in row && !("neighbor" in row) && !("original" in row)) || stages.some(stage => stage in row));
  const end = events.pop();
  if (end?.leases !== 0 || end.reads !== 0 || "selection" in end ||
      ("offscreen_finished" in end) !== (expected === undefined)) {
    throw new Error(`Run ${run}: missing completion or outstanding leases/reads`);
  }
  const count = expected ?? end.offscreen_finished;
  if (!Number.isSafeInteger(count) || count < 1 || events.length !== count * stages.length) {
    throw new Error(`Run ${run}: missing or duplicate zoom events`);
  }
  const requests = loupeRequests(trace);
  const shared = new Set(measurements.filter(row => row.original === "shared").map(row => row.selection));
  const previews = Map.groupBy(measurements.filter(row => Number.isSafeInteger(row.sample)), row => row.sample);
  return Array.from({ length: count }, (_, i) => {
    const selection = i + 1;
    const rows = events.slice(i * stages.length, (i + 1) * stages.length);
    const { delay_ms: delay, base, full_ready: ready } = rows[0];
    const [input, response, focus, viewport, leave] = rows.map((row, j) => row[stages[j]]);
    // Input and leave start at selection. Actual starts the other clocks.
    // Each timestamp was rounded independently to 0.01 ms.
    if (rows.some((row, j) => row.selection !== selection || !Number.isFinite(row[stages[j]]) ||
        stages.some((key, k) => k !== j && key in row)) ||
        delay !== delays[i % delays.length] || input < delay || response < 0 ||
        response > focus || focus > viewport || leave + 0.02 < input + viewport ||
        !["true", "false"].includes(base) || !["true", "false"].includes(ready) ||
        rows.at(-1).cancelled !== "false") {
      throw new Error(`Run ${run}: invalid zoom events at selection ${selection}`);
    }
    const samples = previews.get(selection);
    const reused = samples?.length === 1 ? samples[0].preview_reused : undefined;
    const { loupe, full, outcome } = requests.get(String(selection)) ?? {};
    // Both endpoints are Core timestamps. GPUI input and delivery use other clocks.
    const paired = Number.isSafeInteger(loupe) && Number.isSafeInteger(full) && full >= loupe;
    return { run, selection, delay, base: base === "true", fullReady: ready === "true",
      loupeRequest: loupe != null && outcome ? outcome : "unknown",
      loupeToFullRequestMs: paired ? (full - loupe) / 1000 : null,
      originalShared: shared.has(selection) ? true : null,
      preview: reused === "true" ? "reused" : reused === "false" ? "notReused" : "unknown",
      input, response, focus, viewport, leave };
  });
}

function summarize(rows) {
  const fullReady = rows.filter(row => row.fullReady).length;
  return { count: rows.length, fullReady, fullReadyRate: fullReady / rows.length,
    ...zoomResponses(rows),
    loupeToFullRequestMs: distribution(rows.map(row => row.loupeToFullRequestMs).filter(Number.isFinite)),
    originalSharedCount: rows.filter(row => row.originalShared).length || null,
    ...Object.fromEntries(["input", "response", "focus", "viewport", "leave"].map(key =>
      [key, distribution(rows.map(row => row[key]))])) };
}

export function gpuiZoomReport(inputs) {
  if (!inputs.length || new Set(inputs).size !== inputs.length) throw new Error("Pass distinct GPUI zoom reports");
  const windowed = inputs[0].trimStart().startsWith("{");
  const runs = [];
  const resources = [];
  let sequence;
  for (const text of inputs) {
    if (text.trimStart().startsWith("{") !== windowed) throw new Error("Cannot mix window and offscreen runs");
    if (!windowed) {
      const lines = text.split(/\r?\n/);
      const measurements = offscreenRows(lines);
      runs.push(selections(measurements, undefined, runs.length + 1, lines));
      resources.push(offscreenResources(text, measurements));
      continue;
    }
    const { mode, files, samples } = JSON.parse(text);
    sequence ??= JSON.stringify(files);
    if (mode !== "zoom" || !Array.isArray(files) || !files.length || files.some(f => typeof f !== "string" || !f) ||
        !Array.isArray(samples) || !samples.length || sequence !== JSON.stringify(files)) {
      throw new Error("Expected matching GPUI zoom reports");
    }
    for (const [index, sample] of samples.entries()) {
      if (sample.run !== index) throw new Error("Missing or duplicate window run");
      runs.push(selections(sample.measurements, files.length, runs.length + 1, sample.trace));
      resources.push({ peakRssBytes: sample.peakRss ?? null, seconds: sample.seconds ?? null, retainedBytes: null });
    }
  }
  if (runs.some(run => run.length !== runs[0].length)) throw new Error("Different zoom sequence lengths");
  const rows = runs.flat();
  const group = key => Object.fromEntries(Array.from(Map.groupBy(rows, key),
    ([name, subset]) => [name, summarize(subset)]));
  const slowest = (run, metric) => run.reduce((a, b) => a[metric] >= b[metric] ? a : b);
  return { mode: windowed ? "window" : "offscreen", timeUnit: "ms", total: summarize(rows),
    byBase: group(row => row.base ? "withBase" : "withoutBase"), byDelay: group(row => row.delay),
    byLoupeRequest: group(row => row.loupeRequest), byPreview: group(row => row.preview),
    sessions: runs.map((run, i) => ({ resources: resources[i], first: run[0], slowestResponse: slowest(run, "response"),
      slowestFocus: slowest(run, "focus"), slowestViewport: slowest(run, "viewport") })) };
}

if (import.meta.main) {
  const inputs = process.argv.slice(2).map(file => readFileSync(file, "utf8"));
  console.log(JSON.stringify(gpuiZoomReport(inputs), null, 2));
}
