// Offline only. Keep each host and run separate from latency budgets.
import { readFileSync } from "node:fs";
import { distribution, summarizeTrace } from "./preview-work.mjs";

// Group by host submission order. Only native timestamps enter queue
// waits. A cache hit or a join does not add another producer start.
function dispatchByPhase(marks, surface, trace) {
  const starts = new Map();
  const summary = summarizeTrace(trace.split(/\r?\n/), starts);
  if (summary.dropped !== 0 || summary.ambiguous || summary.unmatchedEnds) {
    throw new Error("Incomplete or ambiguous native trace");
  }
  const phases = [];
  const seen = new Set();
  let requests;
  for (const { name, detail } of marks) {
    if (name === surface + ":start") {
      if (requests) throw new Error("Missing previous ready mark");
      requests = [];
    } else if (requests && name === "preview:queued" && detail?.level === "thumbnail") {
      if (!detail.requestId || seen.has(detail.requestId)) throw new Error("Missing or repeated thumbnail ID");
      seen.add(detail.requestId);
      requests.push(detail);
    } else if (name === surface + ":ready") {
      if (!requests || detail?.phase !== phases.length) throw new Error("Inconsistent ready mark");
      const matched = requests.flatMap(({ requestId }) => starts.get(requestId) ?? [])
        .sort((a, b) => a.started - b.started);
      const visible = requests.filter(item => item.priority === "visible");
      const visibleStarts = matched.filter(item => item.thumbnail.startPriority === "Visible");
      const timing = field => distribution(visibleStarts.map(item => item.thumbnail[field]).filter(Number.isFinite));
      phases.push({
        submitted: requests.length,
        matchedRequests: requests.filter(item => starts.has(item.requestId)).length,
        matchedStarts: matched.length,
        visibleInFirstEight: requests.slice(0, 8).filter(item => item.priority === "visible").length,
        visibleInFirstEightStarts: matched.slice(0, 8).filter(item => item.thumbnail.startPriority === "Visible").length,
        visibleQueueWaitUs: distribution(visible.map(item => starts.get(item.requestId)?.thumbnail.queueWaitUs)
          .filter(Number.isFinite)),
        visibleAtStart: {
          count: visibleStarts.length,
          queueWaitUs: timing("queueWaitUs"),
          mediaCallUs: timing("mediaCallUs"),
          decodeGateWaitMs: timing("decodeGateWaitMs"),
        },
      });
      requests = undefined;
    }
  }
  if (requests) throw new Error("Missing final ready mark");
  if (seen.size && !phases.some(phase => phase.matchedRequests)) throw new Error("No matching thumbnail requests");
  return phases;
}

// WebView samples every eighth step, then polls after stopping. A photo
// already displayed on the last step did not wait for that first poll.
function attachCoverage(phases, marks, surface) {
  const last = new Map();
  for (const { name, detail } of marks) {
    if (name !== surface + ":moving" && name !== surface + ":ready") continue;
    if (!Number.isInteger(detail?.phase)) continue;
    const phase = phases[detail.phase];
    if (!phase) throw new Error("Unknown scroll coverage phase");
    const { count, displayed, step, firstReadyMs, allReadyMs } = detail;
    if (name === surface + ":moving") {
      if (!Number.isInteger(step) || step < 1 || step > phase.speeds.length ||
          !Number.isInteger(count) || count < 0 ||
          !Number.isInteger(displayed) || displayed < 0 || displayed > count ||
          step <= (last.get(phase)?.step ?? 0)) {
        throw new Error("Invalid scroll coverage sample");
      }
      last.set(phase, detail);
      const coverage = phase.coverage ??= { photoSamples: 0, emptyPhotoSamples: 0, noImageAfterStopMs: null };
      if (count > 0) {
        coverage.photoSamples++;
        if (!displayed) coverage.emptyPhotoSamples++;
      }
      continue;
    }
    const final = last.get(phase);
    if (!final || final.step !== phase.speeds.length || !final.count || !count) continue;
    if (!Number.isFinite(firstReadyMs) || firstReadyMs < 0 ||
        !Number.isFinite(allReadyMs) || allReadyMs < firstReadyMs) continue;
    phase.coverage.noImageAfterStopMs = final.displayed ? 0 : firstReadyMs;
  }
}

export function scrollReport(text, nativeTrace) {
  const traces = [...text.matchAll(/^scroll_trace=(.*)$/gm)];
  if (traces.length > 1) throw new Error("Expected one GPUI scroll trace per log");
  let marks;
  try {
    marks = JSON.parse(traces[0]?.[1] ?? text)?.marks;
  } catch {
    throw new Error("Expected WebView JSON or a GPUI scroll_trace line");
  }
  if (!Array.isArray(marks)) throw new Error("Missing scroll marks");
  const samples = marks.filter(mark => /^(grid|filmstrip)-scroll:(start|step)$/.test(mark.name));
  if (!samples.length) throw new Error("Missing scroll samples");
  const surface = samples[0].name.split(":")[0];
  if (traces.length && surface !== "grid-scroll") throw new Error("Expected a GPUI grid trace");
  const phases = [];
  let direction = 0;
  let previous;
  for (const { name, t, detail } of samples) {
    const { phase, scrollOffset, viewportSize, step } = detail ?? {};
    if (!Number.isFinite(t) || !Number.isFinite(scrollOffset) || !Number.isFinite(viewportSize) || viewportSize <= 0) {
      throw new Error("Missing or invalid scroll time, position or viewport size");
    }
    if (name === surface + ":start" && phase === phases.length && (!previous || t >= previous.t)) {
      phases.push({ phase, startOffset: scrollOffset, startTime: t, jumps: 0, reversals: [], speeds: [] });
    } else {
      const current = phases.at(-1);
      if (!current || name !== surface + ":step" || phase !== current.phase ||
          step !== current.speeds.length + 1 || t <= previous.t) {
        throw new Error("Inconsistent scroll surface, step or clock");
      }
      // Use the observed axis extent at the end of the step. Never include
      // the pause for readiness between phases in a velocity sample.
      const delta = scrollOffset - previous.scrollOffset;
      current.speeds.push(Math.abs(delta) / viewportSize * 1000 / (t - previous.t));
      if (Math.abs(delta) >= viewportSize) current.jumps++;
      if (delta && direction && Math.sign(delta) !== direction) current.reversals.push(step);
      if (delta) direction = Math.sign(delta);
      current.endOffset = scrollOffset;
      current.elapsedMs = t - current.startTime;
    }
    previous = { t, scrollOffset };
  }
  if (!traces.length) attachCoverage(phases, marks, surface);
  if (nativeTrace !== undefined) {
    if (traces.length) throw new Error("A separate native trace requires WebView JSON");
    const dispatch = dispatchByPhase(marks, surface, nativeTrace);
    for (const phase of phases) phase.dispatch = dispatch[phase.phase];
  }
  return {
    host: traces.length ? "gpui" : "webview", surface,
    phases: phases.map(({ speeds, startTime, ...phase }) => {
      if (!speeds.length) throw new Error("Missing scroll steps");
      return { ...phase, viewportsPerSecond: distribution(speeds) };
    }),
  };
}

if (import.meta.main) {
  if (!process.argv[2]) throw new Error("Pass WebView scroll JSON or GPUI scroll logs");
  if (process.argv[2] === "--native") {
    if (process.argv.length !== 5) throw new Error("Pass --native report.json stderr.log");
    console.log(JSON.stringify(scrollReport(readFileSync(process.argv[3], "utf8"), readFileSync(process.argv[4], "utf8"))));
  } else {
    for (const file of process.argv.slice(2)) console.log(JSON.stringify(scrollReport(readFileSync(file, "utf8"))));
  }
}
