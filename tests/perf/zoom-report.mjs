// Re-read one set of comparable WebView sessions without launching the app.
import { readFileSync } from "node:fs";
import { extname } from "node:path";
import { panMoves, zoomImageErrors, zoomSamples } from "./perf-e2e.mjs";
import { distribution } from "./preview-work.mjs";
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
    const samples = zoomSamples(marks, files, mode === "loupe-pan").map(({ file, ...sample }, i) =>
      ({ selection: i + 1, format: extname(file).slice(1).toUpperCase(), ...sample }));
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
  const reports = process.argv.slice(2).map(file => JSON.parse(readFileSync(file, "utf8")));
  const result = zoomReport(reports);
  console.log(JSON.stringify(result, null, 2));
  if (result.errorCount) {
    console.error(`${result.errorCount} image delivery error(s), see sessions[].errors`);
    process.exitCode = 1;
  }
}
