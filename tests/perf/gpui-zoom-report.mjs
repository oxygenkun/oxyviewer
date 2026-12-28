// One comparable set of saved GPUI zoom runs. Never pool simulated and window frames.
import { readFileSync } from "node:fs";
import { distribution } from "./preview-work.mjs";

const stages = ["input_ms", "response_proxy_ms", "focus_proxy_ms", "viewport_proxy_ms", "leave_ms"];
const delays = [0, 50, 150, 500];

function offscreenRows(text) {
  return text.split(/\r?\n/).filter(line => /^(selection|offscreen_finished|leases|reads)=/.test(line)).map(line => {
    const row = {};
    for (const token of line.trim().split(/\s+/)) {
      const pair = /^(\w+)=(\S+)$/.exec(token);
      if (!pair || Object.hasOwn(row, pair[1])) throw new Error("Malformed or duplicate GPUI field");
      row[pair[1]] = /^\d+(\.\d+)?$/.test(pair[2]) ? Number(pair[2]) : pair[2];
    }
    return row;
  });
}

function selections(measurements, expected, run) {
  const events = measurements.filter(row =>
    "leases" in row || "reads" in row || "offscreen_finished" in row ||
    ("selection" in row && !("neighbor" in row)) || stages.some(stage => stage in row));
  const end = events.pop();
  if (end?.leases !== 0 || end.reads !== 0 || "selection" in end ||
      ("offscreen_finished" in end) !== (expected === undefined)) {
    throw new Error(`Run ${run}: missing completion or outstanding leases/reads`);
  }
  const count = expected ?? end.offscreen_finished;
  if (!Number.isSafeInteger(count) || count < 1 || events.length !== count * stages.length) {
    throw new Error(`Run ${run}: missing or duplicate zoom events`);
  }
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
    return { run, selection, delay, base: base === "true", fullReady: ready === "true",
      input, response, focus, viewport, leave };
  });
}

function summarize(rows) {
  const fullReady = rows.filter(row => row.fullReady).length;
  return { count: rows.length, fullReady, fullReadyRate: fullReady / rows.length,
    ...Object.fromEntries(["input", "response", "focus", "viewport", "leave"].map(key =>
      [key, distribution(rows.map(row => row[key]))])) };
}

export function gpuiZoomReport(inputs) {
  if (!inputs.length || new Set(inputs).size !== inputs.length) throw new Error("Pass distinct GPUI zoom reports");
  const windowed = inputs[0].trimStart().startsWith("{");
  const runs = [];
  let sequence;
  for (const text of inputs) {
    if (text.trimStart().startsWith("{") !== windowed) throw new Error("Cannot mix window and offscreen runs");
    if (!windowed) {
      runs.push(selections(offscreenRows(text), undefined, runs.length + 1));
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
      runs.push(selections(sample.measurements, files.length, runs.length + 1));
    }
  }
  if (runs.some(run => run.length !== runs[0].length)) throw new Error("Different zoom sequence lengths");
  const rows = runs.flat();
  const group = key => Object.fromEntries(Array.from(Map.groupBy(rows, key),
    ([name, subset]) => [name, summarize(subset)]));
  const slowest = (run, metric) => run.reduce((a, b) => a[metric] >= b[metric] ? a : b);
  return { mode: windowed ? "window" : "offscreen", timeUnit: "ms", total: summarize(rows),
    byBase: group(row => row.base ? "withBase" : "withoutBase"), byDelay: group(row => row.delay),
    sessions: runs.map(run => ({ first: run[0], slowestResponse: slowest(run, "response"),
      slowestFocus: slowest(run, "focus"), slowestViewport: slowest(run, "viewport") })) };
}

if (import.meta.main) {
  const inputs = process.argv.slice(2).map(file => readFileSync(file, "utf8"));
  console.log(JSON.stringify(gpuiZoomReport(inputs), null, 2));
}
