import assert from "node:assert/strict";
import test from "node:test";
import { gpuiZoomReport, windowReplayCount } from "./gpui-zoom-report.mjs";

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

function motionReport(scenario, files, events, scenes, frames) {
  const mode = ["rapid", "tour"].includes(scenario) ? "rapid" : "zoom";
  const metal_zoom = JSON.stringify({ late: false, cutoff: 3, scenes, frames });
  const measurements = [...events, rows.at(-1), { metal_zoom }];
  const count = windowReplayCount(measurements, 1, scenario, files);
  assert.equal(count, events.at(-1).selection);
  const input = JSON.stringify({ mode, scenario, files, samples: [{ run: 0, measurements }] });
  return gpuiZoomReport([input], scenario).sessions[0].metal[0];
}

test("measures each pan and rezoom from its own input, with one clock for both Fit layers", () => {
  const events = [
    ...rows.slice(0, 4),
    { selection: 1, pan_step: 1, pan_proxy_ms: 15, offset_px: 1024 },
    { selection: 1, pan_step: 2, pan_proxy_ms: 15, offset_px: 0 },
    { selection: 1, fit_proxy_ms: 12, fit_tiles: 0 },
    { selection: 1, fit_preview_proxy_ms: 28 },
    { selection: 1, rezoom_proxy_ms: 25 },
    { selection: 1, leave_ms: 180, cancelled: "false" },
  ];
  const scenes = [
    [1, 3, 2, 2.01, 1, 0], [1, 2, 2.04, 2.042, 2, 0], [1, 3, 2.04, 2.044, 2, 0],
    [1, 3, 2.06, 2.061, 3, 0], [1, 1, 2.08, 2.081, 4, 0], [1, 3, 2.08, 2.096, 4, 0],
    [1, 3, 2.11, 2.13, 5, 0],
  ];
  const frames = [
    [0, 2.012, 2.013, 2.045], [1, 2.043, 2.044, 2.061], [2, 2.045, 2.046, 0],
    [3, 2.062, 2.063, 2.085], [4, 2.082, 2.085, 2.101], [5, 2.098, 2.100, 2.116],
    [6, 2.131, 2.132, 2.150],
  ];
  const measure = steps => motionReport("pan-step", ["a.JPG"], events, steps, frames);
  const [zoom] = measure(scenes).selections;
  assert.equal(zoom.viewport.presentedMs, 45);
  assert.equal(zoom.panOut.focus.presentedMs, 21);
  assert.equal(zoom.panOut.viewport, null);
  assert.deepEqual(zoom.panOut.missing, { viewport: { drawn: 1, submitted: 1, pending: 0, zero: 1 } });
  assert.equal(zoom.panBack.viewport.presentedMs, 25);
  assert.equal(zoom.panBack.missing, undefined);
  assert.equal(zoom.fit.response.presentedMs, 21);
  assert.equal(zoom.fit.preview.presentedMs, 36);
  assert.equal(zoom.fit.focus, undefined);
  assert.equal(zoom.rezoom.viewport.presentedMs, 40);
  assert.equal(zoom.rezoom.proxyMs.viewport, 25);
  for (const [index, field, value] of [[3, 4, 2], [4, 1, 2], [4, 2, 2.05], [5, 2, 2.09], [6, 4, 6]]) {
    const changed = structuredClone(scenes);
    changed[index][field] = value;
    assert.throws(() => measure(changed), /Invalid Metal/);
  }
});

test("binds timed visits to clicks, even with repeated selections and no drawable", () => {
  const events = [
    { reselect: 1, after_ms: 83 },
    { selection: 1, leave_ms: 84, cancelled: "true" },
    { selection: 2, leave_ms: 83, cancelled: "true" },
    ...rows.slice(0, 5).map(row => ({ ...row, selection: 3 })),
  ];
  const scenes = [
    [1, 1, 2, 2.05, 0, 1], [1, 3, 2.083, 2.09, 0, 2], [3, 3, 2.25, 2.26, 1, 4],
  ];
  const frames = [[0, 2.06, 2.062, 2.091], [1, 2.11, 2.12, 2.131], [2, 2.27, 2.28, 2.29]];
  const measure = steps => motionReport("rapid", ["a.JPG", "a.JPG", "b.JPG", "c.JPG"], events, steps, frames);
  const { visits, selections } = measure(scenes);
  assert.deepEqual(visits.map(row => row.selection), [1, 1, 2]);
  assert.equal(visits[0].response.presentedMs, 91);
  assert.equal(visits[0].preview, null);
  assert.equal(visits[1].preview.presentedMs, 48);
  assert.equal(visits[2].response, null);
  assert.deepEqual(visits[2].missing.response, { drawn: 0, submitted: 0, pending: 0, zero: 0 });
  assert.equal(selections.length, 1);
  assert.equal(selections[0].selection, 3);
  assert.equal(selections[0].viewport.presentedMs, 40);
  const wrong = structuredClone(scenes);
  wrong[1][5] = 3;
  assert.throws(() => measure(wrong), /Invalid Metal/);
});
