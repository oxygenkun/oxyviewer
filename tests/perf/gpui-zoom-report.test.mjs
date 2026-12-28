import assert from "node:assert/strict";
import test from "node:test";
import { gpuiZoomReport } from "./gpui-zoom-report.mjs";

const measurements = [0, 50, 150, 500].flatMap((delay, index) => {
  const selection = index + 1;
  return [
    { selection, delay_ms: delay, input_ms: delay + 1, base: String(index > 0), full_ready: String(index === 3) },
    { selection, response_proxy_ms: 10 },
    { selection, focus_proxy_ms: 20 },
    { selection, viewport_proxy_ms: index === 1 ? 70 : 25 },
    { selection, leave_ms: delay + 80, cancelled: "false" },
  ];
});
const lines = [...measurements, { offscreen_finished: 4, leases: 0, reads: 0 }]
  .map(row => Object.entries(row).map(([key, value]) => `${key}=${value}`).join(" "));
const log = lines.join("\n");
const windowReport = JSON.stringify({
  mode: "zoom", files: ["private", "b", "c", "d"],
  samples: [0, 1].map(run => ({ run, measurements: [
    { delivery: "tiles" }, ...measurements, { selection: 4, neighbor: 1 }, { leases: 0, reads: 0 },
  ] })),
});

test("summarizes comparable runs, grouping by requested delay, not actual input time", () => {
  const report = gpuiZoomReport([log, "offscreen=1 grid=1024\r\n" + log.replace("=70", "=90").replace("=130", "=150")]);
  assert.equal(report.mode, "offscreen");
  assert.equal(report.total.count, 8);
  assert.equal(report.total.fullReadyRate, 0.25);
  assert.equal(report.byBase.withoutBase.count, 2);
  assert.equal(report.byBase.withBase.count, 6);
  assert.deepEqual(report.byDelay[50].viewport, { count: 2, p50: 70, p95: 90, max: 90 });
  assert.equal(report.byDelay[500].fullReadyRate, 1);
  assert.equal(report.sessions[1].first.input, 1);
  assert.equal(report.sessions[1].slowestViewport.selection, 2);
  assert.equal(report.sessions[1].slowestViewport.run, 2);
});

test("keeps window samples separate, omits paths and checks the saved sequence", () => {
  const report = gpuiZoomReport([windowReport]);
  assert.equal(report.mode, "window");
  assert.equal(report.total.count, 8);
  assert.ok(!JSON.stringify(report).includes("private"));
  assert.throws(() => gpuiZoomReport([windowReport, log]), /mix/);
  assert.throws(() => gpuiZoomReport([windowReport, windowReport.replace("private", "other")]), /matching/);
  assert.throws(() => gpuiZoomReport([windowReport.replace('"run":1', '"run":0')]), /duplicate/);
  assert.throws(() => gpuiZoomReport([windowReport.replace('"reads":0', '"reads":1')]), /leases/);
});

test("rejects mismatched selections, reordered or duplicate events, cancellation and unfinished runs", () => {
  for (const bad of [
    log.replace(lines[1], ""), log.replace(lines[2], lines[1]),
    log.replace("selection=2 response", "selection=1 response"),
    log.replace("delay_ms=50", "delay_ms=0"), log.replace("input_ms=51", "input_ms=30"),
    log.replace("base=false", "base=0"), log.replace("full_ready=false", "full_ready=unknown"),
    log.replace("focus_proxy_ms=20", "focus_proxy_ms=NaN"), log.replace("leave_ms=80", "leave_ms=10"),
    log.replace("response_proxy_ms=10", "response_proxy_ms=30"),
    log.replace("cancelled=false", "cancelled=true"), log.replace("base=false", "base=false base=true"),
    log.replace("leases=0", "leases=1"), log.replace("finished=4", "finished=5"),
    lines.slice(0, -1).join("\n"), log + "\n" + lines.at(-1),
    windowReport.replace('"zoom"', '"rapid"'), windowReport.replace('"neighbor"', '"pan_step"'),
  ]) assert.throws(() => gpuiZoomReport([bad]));
  assert.throws(() => gpuiZoomReport([log, log]), /distinct/);
});
