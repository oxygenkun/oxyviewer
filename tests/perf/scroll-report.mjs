// Offline only. Keep each host and run separate from latency budgets.
import { readFileSync } from "node:fs";
import { distribution } from "./preview-work.mjs";

export function scrollReport(text) {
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
  for (const file of process.argv.slice(2)) console.log(JSON.stringify(scrollReport(readFileSync(file, "utf8"))));
}
