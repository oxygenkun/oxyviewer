import assert from "node:assert/strict";
import test from "node:test";
import { gpuiZoomReport } from "./gpui-zoom-report.mjs";

const rows = [
  { selection: 1, delay_ms: 0, input_ms: 0.1, base: "true", full_ready: "false" },
  { selection: 1, response_proxy_ms: 10 },
  { selection: 1, focus_proxy_ms: 20 },
  { selection: 1, viewport_proxy_ms: 30 },
  { selection: 1, leave_ms: 45, cancelled: "false" },
  { leases: 0, reads: 0 },
];

const first = {
  late: false, cutoff: 2.05,
  scenes: [[1, 1, 2, 2.001], [1, 2, 2, 2.009], [1, 3, 2, 2.015], [1, 3, 2, 2.025]],
  frames: [
    [0, 2.002, 2.003, 0], [0, 2.006, 2.008, 2.020],
    [1, 2.012, 2.014, 2.036], [3, 2.028, 2.030, null],
  ],
};
const late = { ...first, late: true, cutoff: 2.11, frames: [
  ...first.frames.slice(0, 3), [3, 2.028, 2.030, 2.052],
] };
const capture = (...snapshots) => JSON.stringify({
  mode: "zoom", scenario: "zoom", files: ["camera.JPG"],
  samples: [{ run: 0, measurements: [...rows, ...snapshots.map(s => ({ metal_zoom: JSON.stringify(s) }))] }],
});

test("keeps skipped, repeated, unsubmitted and pending draws separate from the later snapshot", () => {
  const report = gpuiZoomReport([capture(first, late)]);
  assert.equal(report.metalPresentation, true);
  const [before, after] = report.sessions[0].metal;
  assert.equal(before.unsubmitted, 1);
  assert.equal(before.repeated, 1);
  assert.equal(before.zeroPresentation, 1);
  assert.equal(before.pendingPresentation, 1);
  assert.equal(before.selections[0].response.presentedMs, 20);
  assert.equal(before.selections[0].focus.presentedMs, 36);
  assert.equal(before.selections[0].viewport, null);
  assert.equal(after.afterFirstSnapshotMs, 60);
  assert.equal(after.pendingPresentation, 0);
  assert.equal(after.selections[0].viewport.gpuEndMs, 30);
  assert.equal(after.selections[0].viewport.presentedMs, 52);
  assert.equal(report.sessions[0].first.viewport, 30);
});

test("uses the earliest confirmed coverage and keeps missing GPU times unknown", () => {
  const data = { ...first, frames: [[3, 2.028, null, 2.045], [3, 2.030, 0, 2.042]] };
  const [result] = gpuiZoomReport([capture(data)]).sessions[0].metal;
  assert.equal(result.pendingGPU, 1);
  assert.equal(result.zeroGPU, 1);
  assert.equal(result.selections[0].response.frame, 1);
  assert.equal(result.selections[0].focus.gpuEndMs, null);
  assert.equal(result.selections[0].viewport.presentedMs, 42);
});

test("rejects cross-selection data, impossible times and corrections to completed draws", () => {
  for (const data of [
    { scenes: [[2, 1, 2, 2.001]] }, { scenes: [...first.scenes, [1, 1, 2.1, 2.11]] },
    { frames: [[4, 2.02, null, null]] }, { frames: [[1, 2.001, null, null]] },
    { frames: [[1, 2.01, 2.04, 2.03]] }, { frames: [[1, 2.01, 2.04, 2.07]] },
  ]) assert.throws(() => gpuiZoomReport([capture({ ...first, ...data })]), /Invalid Metal/);
  const changed = structuredClone(late);
  changed.frames[0][3] = 2.01;
  assert.throws(() => gpuiZoomReport([capture(first, changed)]), /Invalid Metal/);
});

test("separates instrumented runs from ordinary windows in both comparison orders", () => {
  assert.equal(gpuiZoomReport([capture()]).metalPresentation, undefined);
  for (const pair of [[capture(first), capture()], [capture(), capture(first)]]) {
    assert.throws(() => gpuiZoomReport(pair, "zoom", { compare: true }), /Cannot mix ordinary/);
  }
  const log = rows.map(row => Object.entries(row).map(entry => entry.join("=")).join(" "));
  log.push("metal_zoom=" + JSON.stringify(first), "smoke complete: 1 previews", "core stopped");
  assert.equal(gpuiZoomReport([log.join("\n")]).sessions[0].metal[0].pendingPresentation, 1);
});
