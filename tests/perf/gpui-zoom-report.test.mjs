import assert from "node:assert/strict";
import test from "node:test";
import { gpuiNeighborOrder, gpuiZoomReport, replayOptions, replaySelections } from "./gpui-zoom-report.mjs";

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
  assert.equal(report.byReadiness.full.count, 2);
  assert.equal(report.byReadiness.baseBeforeFull.count, 4);
  assert.equal(report.byReadiness.withoutBase.count, 2);
  assert.equal(report.sessions[1].first.input, 1);
  assert.equal(report.sessions[1].slowestViewport.selection, 2);
  assert.equal(report.sessions[1].slowestViewport.run, 2);
});

test("separates Actual layer construction from the response callback without inventing legacy timings", () => {
  const captured = JSON.parse(windowReport);
  const response = captured.samples[0].measurements.find(row => "response_proxy_ms" in row);
  const read = () => gpuiZoomReport([JSON.stringify(captured)]);
  assert.equal(read().total.responseLayerMs, null);
  response.response_layer_ms = 7.88;
  assert.deepEqual(read().byDelay[0].layerToResponseMs, { count: 1, p50: 2.12, p95: 2.12, max: 2.12 });
  assert.equal(read().sessions[0].first.responseLayerMs, 7.88);
  for (const invalid of [-1, 10.01, null, "7.88"]) {
    response.response_layer_ms = invalid;
    assert.throws(read, /response_layer_ms/);
  }
});

test("a stalled window fails even after all four proxy measurements and a clean shutdown", () => {
  const saved = JSON.parse(windowReport);
  const rows = saved.samples[0].measurements;
  rows.splice(-1, 0, { zoom_stall: 4, quiet_ms: 10000, visible: "false" });
  assert.equal(replaySelections(saved.files, rows), null);
  assert.throws(() => gpuiZoomReport([JSON.stringify(saved)]), /stalled/);
  assert.throws(() => gpuiZoomReport([log + "\nzoom_stall=4 quiet_ms=10000"]), /stalled/);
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

test("compares offscreen scans only with the same workload and reports the drain separately", () => {
  const withScan = summary => log.replace("offscreen_finished", summary + "\noffscreen_finished");
  const start = "offscreen_zoom_start=after_open\n";
  const loaded = withScan("zoom_scan=scan files=4 zoom_us=1200000 directories_us=250000 index_us=1510000 embedded_us=400000 tags_us=1100000");
  const control = withScan("zoom_scan=control files=4 zoom_us=1200000");
  const frames = [0, 50000, 102000].map(us => `offscreen=1 trace_us=${us}\n`).join("");
  const report = gpuiZoomReport([start + frames + loaded, start + loaded]);
  const scan = report.sessions[0].scan;
  assert.equal(scan.mode, "scan");
  assert.equal(scan.zoomMs, 1200);
  assert.equal(scan.indexMs, 1510);
  assert.equal(scan.tagsMs, 1100);
  assert.equal(scan.drainMs, 310);
  assert.equal(scan.intervalsOver50Ms, 1);
  assert.equal(scan.repeats, 1);
  assert.equal(scan.embeddedAtExit, undefined);
  assert.equal(report.sessions[1].scan.frameIntervalsMs, null);
  assert.equal(gpuiZoomReport([start + control]).sessions[0].scan.mode, "control");
  assert.throws(() => gpuiZoomReport([start + control, start + loaded]), /mix.*scan/);
  assert.throws(() => gpuiZoomReport([start + log, start + control]), /mix.*scan/);
  const repeated = loaded.replace("files=4", "files=12 repeats=3 embedded_at_exit=7").replace("tags_us=1100000", "tags_us=1600000");
  const progress = gpuiZoomReport([start + repeated]).sessions[0].scan;
  assert.equal(progress.repeats, 3);
  assert.equal(progress.files, 12);
  assert.equal(progress.embeddedAtExit, 7);
  assert.equal(progress.drainMs, 400);
  assert.equal(gpuiZoomReport([start + control.replace("files=4", "files=12 repeats=3")]).sessions[0].scan.files, 12);
  assert.throws(() => gpuiZoomReport([start + loaded, start + repeated]), /mix.*scan/);
  for (const malformed of [loaded.replace("files=4", "files=3"), loaded.replace("tags_us=1100000", "tags_us=1"),
    repeated.replace("repeats=3", "repeats=2"), repeated.replace("embedded_at_exit=7", "embedded_at_exit=13"),
    repeated.replace(" embedded_at_exit=7", ""), repeated.replace("files=12 repeats=3", "files=0 repeats=0"),
    loaded.replace(" index_us=1510000", ""), loaded.replace("zoom_scan=scan", "zoom_scan=control"),
    loaded.replace("zoom_scan=", "zoom_scan=scan\nzoom_scan=")]) {
    assert.throws(() => gpuiZoomReport([start + malformed]), /scan/);
  }
});

test("keeps index-only zoom timing separate from tag scans and controls", () => {
  const start = "offscreen_zoom_start=after_open\n";
  const timing = "files=8 repeats=2 zoom_us=1200000";
  const indexed = `zoom_scan=index ${timing} directories_us=220000 index_us=1510000`;
  const withLoad = line => start + log.replace("offscreen_finished", line + "\noffscreen_finished");
  const read = line => gpuiZoomReport([withLoad(line)]).sessions[0].scan;
  assert.deepEqual(read(indexed), {
    mode: "index", files: 8, repeats: 2, zoomMs: 1200, directoriesMs: 220, indexMs: 1510,
    drainMs: 310, frameIntervalsMs: null, intervalsOver50Ms: null,
  });
  assert.equal(read(indexed.replace("1510000", "520000")).drainMs, 0);
  for (const invalid of [indexed.replace("1510000", "1"), indexed.replace(" index_us=1510000", ""),
    indexed.replace("files=8 repeats=2", "files=4"), indexed.replace("index ", "scan "),
    indexed + " tags_us=2000000", indexed + " embedded_at_exit=0"]) {
    assert.throws(() => read(invalid), /scan/);
  }
  for (const other of [`zoom_scan=control ${timing}`,
    indexed.replace("index ", "scan ") + " embedded_at_exit=8 embedded_us=300000 tags_us=900000"]) {
    assert.throws(() => gpuiZoomReport([withLoad(indexed), withLoad(other)]), /mix.*scan/);
  }
});

test("keeps offscreen scan storage comparable by parent, profile volume and ordered foreground inputs", () => {
  const capture = summary => log.replace("offscreen_finished", summary + "\noffscreen_finished");
  const read = (...runs) => gpuiZoomReport(runs.map(capture)).sessions[0].scan;
  const control = "zoom_scan=control files=8 repeats=2 zoom_us=1200000";
  const index = control.replace("=control", "=index") + " directories_us=250000 index_us=1510000";
  const scan = index.replace("=index", "=scan") + " embedded_at_exit=3 embedded_us=400000 tags_us=1100000";
  const fields = " scan_parent=custom profile_volume=separate scan_volumes=sdus";
  for (const summary of [control, index, scan]) {
    const previous = read(summary);
    assert.ok(!("storage" in previous));
    const current = summary + fields;
    assert.deepEqual(read(current, current.replace("1200000", "1300000")), { ...previous, storage: {
      parent: "custom", profileVolume: "separate", foregroundVolumes: ["shared", "separate", "unknown", "shared"],
    } });
    for (const mismatch of [summary, current.replace("custom", "profile"),
      current.replace("separate", "shared"), current.replace("sdus", "dsus")]) {
      assert.throws(() => read(current, mismatch), /mix.*scan/);
    }
  }
  assert.equal(read(control + fields.replace("separate", "unknown")).storage.profileVolume, "unknown");
  assert.throws(() => read(control.replace("files=8 repeats=2", "files=4") + fields), /scan/);
  for (const bad of [fields.replace(" scan_parent=custom", ""), fields.replace(" profile_volume=separate", ""),
    fields.replace(" scan_volumes=sdus", ""), fields.replace("custom", "other"), fields.replace("separate", "other"),
    fields.replace("sdus", "sdx1"), fields.replace("sdus", "1234"), fields.replace("sdus", "sdu"),
    fields.replace("sdus", "sduss"), fields + " extra=1"]) {
    assert.throws(() => read(scan + bad), /scan/);
  }
});

test("separates offscreen scan UI deliveries from historical Core-only observations", () => {
  const read = (...runs) => gpuiZoomReport(runs.map(summary =>
    log.replace("offscreen_finished", summary + "\noffscreen_finished"))).sessions[0].scan;
  const control = "zoom_scan=control files=8 repeats=2 zoom_us=1200000";
  const index = control.replace("=control", "=index") + " directories_us=250000 index_us=1510000";
  const scan = index.replace("=index", "=scan") + " embedded_at_exit=3 embedded_us=400000 tags_us=1100000";
  const storage = " scan_parent=profile profile_volume=shared scan_volumes=ssss";
  const idle = " ui_selected=0 ui_batches=0 ui_marks=0 ui_tags=0";
  const active = " ui_selected=2 ui_batches=4 ui_marks=513 ui_tags=1";
  for (const mode of [control, index, scan]) {
    const old = mode + storage;
    assert.ok(!("uiAtZoomEnd" in read(old)));
    assert.deepEqual(read(old + active, old + idle).uiAtZoomEnd, { selected: 2, batches: 4, marks: 513, tags: 1 });
    assert.deepEqual(read(old + idle).uiAtZoomEnd, { selected: 0, batches: 0, marks: 0, tags: 0 });
    assert.throws(() => read(old, old + idle), /mix.*scan/);
    assert.throws(() => read(old + active, old), /mix.*scan/);
    assert.throws(() => read(mode + active), /scan/);
    for (const bad of [active.replace(" ui_marks=513", ""), active.replace("=513", "=-1"),
      active.replace("=513", "=9007199254740992"), active.replace("=4", "=0"),
      active.replace("=2", "=0.5"), active.replace("ui_tags", "ui_other")]) {
      assert.throws(() => read(old + bad), /scan/);
    }
  }
});

test("times one playback and seek between the first zoom and the next photo of a scan", () => {
  const video = "zoom_video=1 opened_us=620000 first_us=750000 seek_us=750010 advanced_us=805000 closed_us=980000 position_ms=2542";
  const timing = "files=4 repeats=1 zoom_us=2200000";
  const control = `zoom_scan=control ${timing}`;
  const index = `zoom_scan=index ${timing} directories_us=300000 index_us=2000000`;
  const scan = index.replace("=index", "=scan") + " embedded_at_exit=3 embedded_us=500000 tags_us=2300000";
  const capture = (summary, record = video, at = 4) => {
    const rows = lines.slice(0, -1);
    rows[4] = rows[4].replace("leave_ms=80", "leave_ms=1000");
    rows.splice(at, 0, record);
    return ["offscreen_zoom_start=after_open", ...rows, summary, lines.at(-1)].join("\n");
  };
  const read = text => gpuiZoomReport([text]).sessions[0].scan.video;
  for (const summary of [control, index, scan]) {
    assert.deepEqual(read(capture(summary)), {
      openedMs: 620, firstMs: 750, seekMs: 750.01, advancedMs: 805, closedMs: 980, positionMs: 2542,
      openToFirstMs: 130, seekToAdvanceMs: 54.99, openToCloseMs: 360,
    });
  }
  const tied = video.replace("750010", "750000").replace("980000", "2200000");
  assert.equal(read(capture(control, tied)).seekToAdvanceMs, 55);
  assert.equal(gpuiZoomReport([capture(control), capture(control, tied)]).sessions.length, 2);
  assert.throws(() => gpuiZoomReport([capture(scan), capture(scan, "")]), /mix.*video/);
  const local = scan + " scan_parent=profile profile_volume=shared scan_volumes=ssss";
  assert.deepEqual(read(capture(local)), read(capture(scan)));
  assert.throws(() => gpuiZoomReport([capture(scan), capture(local)]), /mix.*scan/);
  assert.throws(() => gpuiZoomReport([capture(local), capture(local.replace("ssss", "sssu"))]), /mix.*scan/);
  assert.throws(() => gpuiZoomReport([capture(local), capture(local, "")]), /mix.*video/);
  const repeated = ["reselect=1 after_ms=81", ...lines.slice(0, 4), video, lines[4],
    control.replace("files=4", "files=2"), "offscreen_finished=2 leases=0 reads=0"].join("\n");
  assert.throws(() => gpuiZoomReport([repeated], "rapid"), /scan video/);
  assert.throws(() => read(capture(scan).replace(lines.at(-1), "")), /completion/);
  assert.throws(() => read(capture(scan) + "\n" + lines.at(-1)), /zoom events/);
  for (const invalid of [
    capture(""), capture(scan, video, 3), capture(scan, video, 5), capture(scan, video + "\n" + video),
    capture(scan, video.replace("video=1", "video=2")), capture(scan, video.replace("2542", "2500")),
    capture(scan, video.replace(" first_us=750000", "")), capture(scan, video + " extra=1"),
    capture(scan, video.replace("805000", "750009")), capture(scan, video.replace("980000", "2200001")),
    ["offscreen_zoom_start=after_open", ...lines.slice(0, 4), video, lines[4],
      control.replace("files=4", "files=1"), "offscreen_finished=1 leases=0 reads=0"].join("\n"),
  ]) assert.throws(() => read(invalid), /scan video/);
  assert.throws(() => read(capture(scan, video.replace("620000", "1.5"))), /opened_us/);
});

test("counts consecutive repeat inputs without inventing a second media selection", () => {
  const files = ["a", "a", "b", "b", "a"];
  const steps = [
    { reselect: 1, after_ms: 80 }, { selection: 1, leave_ms: 82 },
    { reselect: 2, after_ms: 81 }, { selection: 2, leave_ms: 85 },
    { selection: 3, leave_ms: 410 },
  ];
  assert.deepEqual(replaySelections(files, steps), [1, 1, 2, 2, 3]);
  const reloads = files.map((_, i) => ({ selection: i + 1, leave_ms: 80 }));
  assert.deepEqual(replaySelections(files, reloads), [1, 2, 3, 4, 5]);
  assert.equal(replaySelections(files, reloads.slice(1)), null);
  assert.equal(replaySelections(files, steps.slice(1)), null);
  assert.equal(replaySelections(["a", "b", "b", "b", "a"], steps), null);
  for (const change of [{ reselect: 2 }, { after_ms: -1 }, { leave_ms: 80 }]) {
    assert.equal(replaySelections(files, [{ ...steps[0], ...change }, ...steps.slice(1)]), null);
  }
  assert.throws(() => gpuiZoomReport(["reselect=1 after_ms=80\n" + log]), /reselections/);
});

const rapid = [
  { selection: 1, leave_ms: 83, cancelled: "true" },
  { selection: 2, leave_ms: 91, cancelled: "false" },
  ...measurements.slice(0, 5).map(row => ({ ...row, selection: 3 })),
];
const rapidLog = [...rapid, { offscreen_finished: 3, leases: 0, reads: 0 }]
  .map(row => Object.entries(row).map(([key, value]) => key + "=" + value).join(" ")).join("\n");

test("records the focus and viewport already covered at input independently of Full", () => {
  let selection = 0;
  const measured = log.replaceAll(/full_ready=\w+/g, full =>
    `${full} focus_ready=${++selection >= 2} viewport_ready=${selection >= 3}`);
  const win = JSON.parse(windowReport);
  for (const { measurements } of win.samples) {
    for (const row of measurements.filter(row => "input_ms" in row)) {
      row.focus_ready = String(row.selection >= 2);
      row.viewport_ready = String(row.selection >= 3);
    }
  }
  for (const data of [measured, JSON.stringify(win)]) {
    const { total, sessions, byDelay } = gpuiZoomReport([data]);
    assert.equal(total.fullReadyRate, 0.25);
    assert.equal(total.viewportReadyRate, 0.5);
    assert.equal(total.focusReadyRate, 0.75);
    assert.equal(total.targetUnknown, 0);
    assert.equal(byDelay[50].focusReady, sessions.length);
    assert.equal(byDelay[50].viewportReady, 0);
    assert.deepEqual(sessions[0].timeline[2], {
      selection: 3, fullReady: false, focusReady: true, viewportReady: true, stagesMs: null,
    });
  }
  const rapidInput = rapidLog.replace("input_ms=", "focus_ready=true viewport_ready=false input_ms=");
  const { total, sessions } = gpuiZoomReport([rapidInput], "rapid");
  assert.equal(total.focusReadyRate, 1);
  assert.equal(total.viewportReadyRate, 0);
  assert.equal(sessions[0].timeline[0].focusReady, undefined);
  assert.equal(sessions[0].timeline[2].focusReady, true);
});

test("keeps missing target coverage unknown and rejects inconsistent input fields", () => {
  const add = flags => log.replace("input_ms=", flags + " input_ms=");
  const legacy = gpuiZoomReport([log]);
  assert.equal(legacy.total.focusReadyRate, undefined);
  assert.equal(legacy.sessions[0].timeline, null);
  const unknown = add("focus_ready=unknown viewport_ready=unknown");
  const hit = add("focus_ready=true viewport_ready=true");
  const report = gpuiZoomReport([unknown, hit, log]);
  assert.equal(report.total.targetUnknown, 11);
  assert.equal(report.total.viewportReady, 1);
  assert.equal(report.byDelay[0].focusReadyRate, null);
  assert.equal(report.total.viewportReadyRate, null);
  assert.equal(report.sessions[0].first.focusReady, null);
  for (const flags of ["focus_ready=false", "viewport_ready=true", "focus_ready=false viewport_ready=true",
    "focus_ready=unknown viewport_ready=false", "focus_ready=1 viewport_ready=0"]) {
    assert.throws(() => gpuiZoomReport([add(flags)]), /target coverage/);
  }
  assert.throws(() => gpuiZoomReport([log.replace("leave_ms=", "focus_ready=false leave_ms=")]), /outside/);
});

test("rapid navigation keeps skipped producers separate from the final zoom", () => {
  const trace = [stage(1, 100, "Selected"), stage(1, 111, "FirstThumbnailLayer"),
    stage(3, 205, "Selected"), stage(3, 210, "ZoomInput"), "preview_trace dropped=0"];
  const rows = ["selection=1 neighbor=0 decode_us=330 current=false", rapidLog, ...trace];
  const report = gpuiZoomReport([rows.join("\n")], "rapid");
  const { navigation, timeline, last } = report.sessions[0];
  assert.equal(report.total.count, 1);
  assert.equal(last.selection, 3);
  assert.equal(last.delay, 0);
  assert.equal(last.viewport, 25);
  assert.equal(navigation.cancelled, 1);
  assert.equal(navigation.dwellMs.p95, 91);
  assert.equal(navigation.neighborWork.superseded.count, 1);
  assert.equal(report.total.neighborWork, null);
  assert.equal(timeline.length, 3);
  assert.equal(timeline[0].firstLayer, "thumbnail");
  assert.equal(timeline[1].stagesMs, null);
  assert.equal(timeline[2].stagesMs.input, 0.005);
  assert.throws(() => gpuiZoomReport([rapidLog], "tour"));
  assert.throws(() => gpuiZoomReport([rapidLog], "zoom"));
});

test("rapid and tour verify all steps, matching repeats and manifest order", () => {
  const manifest = (scenario, files, rows) => JSON.stringify({
    mode: "rapid", scenario, files, samples: [{ run: 0, measurements: [...rows, { leases: 0, reads: 0 }] }],
  });
  const paths = ["private/a.jpg", "private/a.jpg", "b.hif", "c.ARW"];
  const steps = [{ reselect: 1, after_ms: 83 }, ...rapid];
  const source = manifest("rapid", paths, steps);
  const report = gpuiZoomReport([source], "rapid");
  assert.equal(report.byFormatAndDelay["ARW/0"].count, 1);
  assert.equal(report.sessions[0].navigation.steps.length, 3);
  assert.equal(report.sessions[0].navigation.steps[0].reselect, 1);
  assert.ok(!JSON.stringify(report).includes("private"));
  assert.throws(() => gpuiZoomReport([source.replace("private/a.jpg", "different")], "rapid"));
  assert.throws(() => gpuiZoomReport([source], "tour"));
  const tour = rapidLog.replace("leave_ms=83", "leave_ms=501").replace("leave_ms=91", "leave_ms=520");
  const window = tour.replace("offscreen_finished=3 ", "") + "\nsmoke complete: 3 previews\ncore stopped";
  assert.equal(gpuiZoomReport([window], "tour").total.count, 1);
  assert.throws(() => gpuiZoomReport([window], "rapid"));
  const slow = source.replace('"after_ms":83', '"after_ms":500')
    .replace('"leave_ms":83', '"leave_ms":501').replace('"leave_ms":91', '"leave_ms":520');
  assert.equal(gpuiZoomReport([slow], "rapid").sessions[0].navigation.dwellMs.p95, 520);
  assert.throws(() => gpuiZoomReport([slow.replace('"scenario":"rapid",', "")], "rapid"));
  assert.throws(() => gpuiZoomReport([source.replace('"after_ms":83', '"after_ms":79')], "rapid"));
  assert.throws(() => gpuiZoomReport([source.replace('"mode":"rapid"', '"mode":"zoom"')], "rapid"));
  const single = [...lines.slice(0, 5), "offscreen_finished=1 leases=0 reads=0"].join("\n");
  assert.throws(() => gpuiZoomReport([single], "tour"));
  for (const invalid of [rapidLog.replace("leave_ms=83", "leave_ms=79"),
    rapidLog.replace("selection=2", "selection=1"), rapidLog.replace("cancelled=true", "cancelled=x"),
    rapidLog.replace("selection=2", "selection=2 focus_proxy_ms=8"),
    rapidLog.replace("delay_ms=0", "delay_ms=50"), rapidLog.replace("leases=0", "leases=1"),
    rapidLog.replace("selection=3 leave_ms=80 cancelled=false", "selection=3 leave_ms=80 cancelled=true")]) {
    assert.throws(() => gpuiZoomReport([invalid], "rapid"));
  }
});

test("offscreen completion counts clicks and the window footer counts selections", () => {
  const repeat = "reselect=1 after_ms=81\n";
  const four = rapidLog.replace("offscreen_finished=3", "offscreen_finished=4");
  const window = rapidLog.replace("offscreen_finished=3 ", "") + "\nsmoke complete: 3 previews\ncore stopped";
  const offscreen = gpuiZoomReport([repeat + four], "rapid");
  const live = gpuiZoomReport([repeat + window], "rapid");
  assert.equal(offscreen.sessions[0].last.selection, 3);
  assert.deepEqual(offscreen.sessions[0].navigation, live.sessions[0].navigation);
  assert.throws(() => gpuiZoomReport([repeat + rapidLog], "rapid"));
  assert.throws(() => gpuiZoomReport([repeat + window.replace("3 previews", "4 previews")], "rapid"));
  assert.throws(() => gpuiZoomReport([rapidLog, repeat + four], "rapid"), /sequences/);
  const other = four.replace("selection=2", "reselect=2 after_ms=82\nselection=2");
  assert.throws(() => gpuiZoomReport([repeat + four, other], "rapid"), /sequences/);
});

const stepRows = [
  { selection: 1, pan_step: 1, pan_proxy_ms: 6, offset_px: 1024 },
  { selection: 1, pan_step: 2, pan_proxy_ms: 7, offset_px: 0 },
  { selection: 1, fit_proxy_ms: 8, fit_tiles: 0 },
  { selection: 1, fit_preview_proxy_ms: 20 },
  { selection: 1, rezoom_proxy_ms: 21 },
];

function panWindow(moves, scenario) {
  return JSON.stringify({ mode: "zoom", scenario, files: ["private/a.JPG"], samples: [{ run: 0,
    measurements: [...measurements.slice(0, 4), ...moves, measurements[4], { leases: 0, reads: 0 }] }] });
}

test("reports both directions from saved corner runs without pooling ordinary zoom or step runs", () => {
  const old = panWindow(stepRows.slice(0, 2).map(({ offset_px, ...row }) => row));
  const current = panWindow(stepRows.slice(0, 2), "pan");
  const result = gpuiZoomReport([old, current], "pan");
  assert.equal(result.scenario, "pan");
  assert.deepEqual(result.total.panOut, { count: 2, p50: 6, p95: 6, max: 6 });
  assert.equal(result.byBase.withoutBase.panBack.max, 7);
  assert.equal(result.total.rezoom, null);
  assert.equal(result.sessions[0].first.focus, 20);
  assert.ok(!JSON.stringify(result).includes("private"));
  assert.throws(() => gpuiZoomReport([old]));
  assert.throws(() => gpuiZoomReport([current], "pan-step"), /scenarios/);
  assert.throws(() => gpuiZoomReport([old], "pan-step"), /pan/);
  assert.throws(() => gpuiZoomReport([windowReport], "pan"));
});

test("Fit and the stable preview share one clock and rezoom starts a new one", () => {
  // Leave at 80 = input 1 + viewport 25 + pans 6 and 7 + stable Fit 20 + rezoom 21.
  const sample = panWindow(stepRows, "pan-step");
  const report = gpuiZoomReport([sample], "pan-step");
  assert.equal(report.byDelay[0].fit.max, 8);
  assert.equal(report.byFormatAndDelay["JPG/0"].fitPreview.max, 20);
  assert.equal(report.sessions[0].last.rezoom, 21);
  const legacy = panWindow(stepRows.slice(0, 3));
  assert.equal(gpuiZoomReport([legacy], "pan-step").total.fitPreview, null);
  assert.throws(() => gpuiZoomReport([legacy, sample], "pan-step"), /sequences/);
  assert.throws(() => gpuiZoomReport([panWindow(stepRows.slice(0, 2)), legacy], "pan-step"), /sequences/);
  for (const invalid of [
    sample.replace('"pan_step":1', '"pan_step":2'), sample.replace('"offset_px":1024', '"offset_px":900'),
    sample.replace('"offset_px":0', '"offset_px":1'), sample.replace('"pan_proxy_ms":7', '"pan_proxy_ms":-1'),
    sample.replace('"fit_tiles":0', '"fit_tiles":1'), sample.replace('"fit_preview_proxy_ms":20', '"fit_preview_proxy_ms":7'),
    sample.replace('"leave_ms":80', '"leave_ms":79'), sample.replace('"rezoom_proxy_ms":21', '"rezoom_proxy_ms":null'),
    sample.replace('"pan_step":1', '"pan_step":1,"viewport_proxy_ms":1'),
    panWindow([...stepRows, stepRows.at(-1)]), panWindow(stepRows.slice(0, 3), "pan-step"),
    panWindow(stepRows.slice(0, 4)), panWindow(stepRows.slice(1)),
  ]) assert.throws(() => gpuiZoomReport([invalid], "pan-step"));
});

test("accepts offscreen pan steps, checking the same ordering and shutdown as window runs", () => {
  const moves = stepRows.map(row => Object.entries(row).map(([k, v]) => `${k}=${v}`).join(" "));
  const text = ["offscreen_zoom_start=after_open", ...lines.slice(0, 4), ...moves, lines[4],
    "offscreen_finished=1 leases=0 reads=0"].join("\n");
  const report = gpuiZoomReport([text], "pan-step");
  assert.equal(report.mode, "offscreen");
  assert.equal(report.total.panBack.p50, 7);
  assert.equal(report.total.rezoom.count, 1);
  assert.throws(() => gpuiZoomReport([text.replace("leases=0", "leases=1")], "pan-step"), /leases/);
  assert.throws(() => gpuiZoomReport([text.replace(moves.slice(3).join("\n"), "")], "pan-step"));
  assert.throws(() => gpuiZoomReport([text], "pan"));
});

test("replays raw window pan logs with trace and process costs, without guessing the files", () => {
  const moves = stepRows.map(row => Object.entries(row).map(([k, v]) => `${k}=${v}`).join(" "));
  const text = ["preview path=/private/photo.JPG", ...lines.slice(0, 4), ...moves, lines[4],
    "leases=0 reads=0 peak_encoded=0 drain_ms=0.00", "smoke complete: 1 previews",
    "preview_trace us=1000 event=loupe_stage id=full-1 stage=Selected",
    "preview_trace us=4500 event=loupe_stage id=full-1 stage=FirstInterimLayer",
    "preview_trace dropped=0", "core stopped", " 1.23 real  0.56 user  0.07 sys",
    " 350012  maximum resident set size", " 297123  peak memory footprint"].join("\r\n");
  const report = gpuiZoomReport([text, text.replace("focus_proxy_ms=20", "focus_proxy_ms=24")], "pan-step");
  assert.equal(report.mode, "window");
  assert.equal(report.source, "window-log");
  assert.equal(report.byFormatAndDelay, null);
  assert.equal(report.sessions[0].first.format, "unknown");
  assert.equal(report.sessions[1].first.focus, 24);
  assert.equal(report.byFirstLayer.interim.selectedToFirstLayerMs.max, 3.5);
  assert.equal(report.total.rezoom.count, 2);
  assert.deepEqual(report.sessions[0].resources, {
    peakRssBytes: 350012, peakFootprintBytes: 297123, peakEncodedBytes: 0, retainedBytes: null,
    seconds: { wall: 1.23, user: 0.56, kernel: 0.07 },
  });
  assert.ok(!JSON.stringify(report).includes("private"));
  assert.throws(() => gpuiZoomReport([text], "pan"));
  assert.throws(() => gpuiZoomReport([text.replace(moves.at(-1), "")], "pan-step"));
});

test("keeps each window registry peak separate and distinguishes an absent measurement from zero", () => {
  const raw = [...lines.slice(0, -1), "leases=0 reads=0 peak_encoded=2541959",
    "smoke complete: 4 previews", "core stopped"].join("\n");
  assert.equal(gpuiZoomReport([raw]).sessions[0].resources.peakEncodedBytes, 2541959);
  const win = JSON.parse(windowReport);
  const footer = win.samples[0].measurements.at(-1);
  footer.peak_encoded = 98321;
  const read = () => gpuiZoomReport([JSON.stringify(win)]).sessions;
  assert.deepEqual(read().map(s => s.resources.peakEncodedBytes), [98321, undefined]);
  for (const invalid of [-1, 0.5, 9007199254740992, "NaN"]) {
    footer.peak_encoded = invalid;
    assert.throws(read, /peak_encoded/);
    assert.throws(() => gpuiZoomReport([raw.replace("2541959", String(invalid))]), /peak_encoded/);
  }
});

test("requires one complete, drained window per log and keeps manifests and offscreen runs separate", () => {
  const raw = [...lines.slice(0, -1), "leases=0 reads=0", "smoke complete: 4 previews", "core stopped"].join("\n");
  assert.equal(gpuiZoomReport([raw]).total.count, 4);
  for (const input of [log, windowReport]) {
    assert.throws(() => gpuiZoomReport([raw, input]), /mix/);
    assert.throws(() => gpuiZoomReport([input, raw]), /mix/);
  }
  for (const invalid of [
    raw.replace("smoke complete: 4 previews", ""), raw.replace("4 previews", "3 previews"),
    raw.replace("core stopped", ""), raw.replace("core stopped", "Core shutdown timed out"),
    raw.replace("reads=0", "reads=1"), raw.replace("leases=0", "leases=1"),
    raw.replace("cancelled=false", "cancelled=true"), raw.replace("core stopped", "core stopped\ncore stopped"),
    raw.replace("smoke complete: 4 previews\ncore stopped", "core stopped\nsmoke complete: 4 previews"),
    "preview_trace event=shutdown_timeout\n" + raw, "Preview failed: test\n" + raw,
    "offscreen_zoom_start=after_open\n" + raw, "offscreen=1\n" + raw, log + "\n" + raw, raw + "\n" + raw,
  ]) assert.throws(() => gpuiZoomReport([invalid]));
});

test("splits the same planned delay by window file extension without guessing offscreen formats", () => {
  const win = JSON.parse(windowReport);
  win.files = ["private/a.Cr2", "C:\\private.folder\\b", "c.HIF", "d.NEF", "e.nef"];
  for (const sample of win.samples) {
    sample.measurements.splice(-1, 0, ...measurements.slice(0, 5).map(row => ({ ...row, selection: 5 })));
  }
  const report = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(report.byDelay[0].count, 4);
  assert.equal(report.byFormatAndDelay["CR2/0"].count, 2);
  assert.equal(report.byFormatAndDelay["NEF/0"].input.max, 1);
  assert.equal(report.byFormatAndDelay["NEF/500"].fullReadyRate, 1);
  assert.equal(report.byFormatAndDelay["unknown/50"].count, 2);
  assert.equal(report.sessions[1].last.format, "NEF");
  assert.ok(!JSON.stringify(report).includes("private"));
  const offscreen = gpuiZoomReport([log]);
  assert.equal(offscreen.sessions[0].first.format, "unknown");
  assert.equal(offscreen.byFormatAndDelay, null);
});

test("separates first drawable time from zoom response within the same delay", () => {
  const cold = log.replace("response_proxy_ms=10", "response_proxy_ms=18");
  const warm = log.replace("base=false", "base=true");
  const report = gpuiZoomReport([cold, warm]);
  const immediate = report.byDelay[0];
  assert.deepEqual(immediate.responseWithBase, { count: 1, p50: 10, p95: 10, max: 10 });
  assert.deepEqual(immediate.responseWithoutBase, { count: 1, p50: 18, p95: 18, max: 18 });
  assert.equal(immediate.response.count, 2);
  assert.equal(report.total.responseWithBase.count, 7);
  assert.equal(report.byDelay[50].responseWithoutBase, null);
  assert.equal(gpuiZoomReport([windowReport]).byDelay[0].responseWithBase, null);
});

test("reports one simultaneous pixel peak separately from per-owner maxima and process RSS", () => {
  const first = "offscreen=1 recent=10 neighbors=70 grid=5 photo=0 tiles=0 interim=2";
  const second = "offscreen=2 recent=20 neighbors=0 grid=7 photo=35 tiles=50 interim=0";
  const timed = [first, second, log, " 3.4 real   4.1 user   0.2 sys", " 2048  maximum resident set size"].join("\n");
  const { resources } = gpuiZoomReport([timed]).sessions[0];
  assert.equal(resources.retainedBytes.frames, 2);
  assert.equal(resources.retainedBytes.maxima.neighbors, 70);
  assert.equal(resources.retainedBytes.peak.selection, 2);
  assert.equal(resources.retainedBytes.peak.neighbors, 0);
  assert.equal(resources.retainedBytes.peak.total, 112);
  assert.equal(resources.retainedBytes.atlasPeak, null);
  assert.equal(resources.retainedBytes.metalPeak, null);
  assert.equal(resources.peakRssBytes, 2048);
  assert.deepEqual(resources.seconds, { wall: 3.4, user: 4.1, kernel: 0.2 });
  assert.throws(() => gpuiZoomReport([timed.replace("photo=35", "photo=-1")]), /bytes/);
  const old = gpuiZoomReport([first.replace(" interim=2", "") + "\n" + log]).sessions[0];
  assert.deepEqual(old.resources, { retainedBytes: null, peakRssBytes: null, seconds: null });
  const window = JSON.parse(windowReport);
  window.samples[0].peakRss = 2345;
  window.samples[0].seconds = resources.seconds;
  const runs = gpuiZoomReport([JSON.stringify(window)]).sessions;
  assert.deepEqual(runs[0].resources, { peakRssBytes: 2345, seconds: resources.seconds, retainedBytes: null });
  assert.equal(runs[1].resources.peakRssBytes, null);
});

test("pairs recent and neighbor bytes in the same frame even when both maxima occur elsewhere", () => {
  const text = [
    "offscreen=1 recent=0 neighbors=90 grid=0 photo=0 tiles=0 interim=0",
    "offscreen=1 recent=55 neighbors=60 grid=0 photo=0 tiles=0 interim=0",
    "offscreen=2 recent=100 neighbors=0 grid=0 photo=0 tiles=40 interim=0",
    log,
  ].join("\n");
  const { retainedBytes } = gpuiZoomReport([text]).sessions[0].resources;
  assert.deepEqual(retainedBytes.warmPeak, { selection: 1, recent: 55, neighbors: 60, total: 115 });
  assert.equal(retainedBytes.peak.total, 140);
  assert.throws(() => gpuiZoomReport([text.replace("recent=55", "recent=9007199254740991")]), /bytes/);
});

test("counts unavailable warm samples and preserves independently observed device and UI bytes", () => {
  const read = (...rows) => gpuiZoomReport([[...rows, log].join("\n")]).sessions[0].resources.retainedBytes;
  const complete = "offscreen=1 recent=2 neighbors=3 grid=4 photo=5 tiles=6 interim=7" +
    " atlas_images=2 atlas_textures=1 atlas_bytes=40 metal_bytes=60 trace_us=11";
  const busy = "offscreen=2 warm_busy=true grid=7 photo=60 tiles=0 interim=1" +
    " atlas_images=3 atlas_textures=2 atlas_bytes=80 metal_bytes=90 trace_us=15";
  const known = read(complete);
  assert.ok(!("warmBusyFrames" in known));
  const mixed = read(busy, complete, busy);
  assert.equal(mixed.frames, 1);
  assert.equal(mixed.warmBusyFrames, 2);
  assert.deepEqual(mixed.warmPeak, known.warmPeak);
  assert.deepEqual(mixed.peak, known.peak);
  assert.deepEqual(mixed.maxima, { ...known.maxima, grid: 7, photo: 60 });
  assert.deepEqual(mixed.atlasPeak, { selection: 2, images: 3, textures: 2, bytes: 80, logicalBytes: null });
  assert.deepEqual(mixed.metalPeak, { selection: 2, bytes: 90, logicalBytes: null, atlasBytes: 80 });
  const unknown = read(busy);
  assert.equal(unknown.frames, 0);
  assert.equal(unknown.warmBusyFrames, 1);
  assert.equal(unknown.peak, null);
  assert.equal(unknown.warmPeak, null);
  assert.deepEqual(unknown.maxima, { recent: null, neighbors: null, grid: 7, photo: 60, tiles: 0, interim: 1 });
  for (const invalid of [busy.replace("true", "false"), busy + " neighbors=0", busy + " recent=3"]) {
    assert.throws(() => read(invalid), /warm_busy/);
  }
  assert.throws(() => read(busy.replace("grid=7", "grid=-3")), /retained bytes/);
});

test("reports the texture allocation peak with logical pixels from that same frame only", () => {
  const first = "offscreen=1 recent=10 neighbors=70 grid=5 photo=0 tiles=0 interim=2";
  const second = "offscreen=2 recent=20 neighbors=0 grid=7 photo=35 tiles=50 interim=0";
  const atlas = " atlas_images=3 atlas_textures=2 atlas_bytes=8388608";
  const next = " atlas_images=5 atlas_textures=1 atlas_bytes=4194304";
  const resources = (...frames) => gpuiZoomReport([
    [...frames, log, " 12345678  maximum resident set size"].join("\n"),
  ]).sessions[0].resources;
  const { retainedBytes, peakRssBytes } = resources(first + atlas, second + next);
  assert.deepEqual(retainedBytes.atlasPeak, {
    selection: 1, images: 3, textures: 2, bytes: 8388608, logicalBytes: 87,
  });
  assert.equal(retainedBytes.peak.total, 112);
  assert.equal(peakRssBytes, 12345678);
  const device = resources(first + atlas + " metal_bytes=9000000", second + next + " metal_bytes=12000000");
  assert.deepEqual(device.retainedBytes.metalPeak, {
    selection: 2, bytes: 12000000, logicalBytes: 112, atlasBytes: 4194304,
  });
  assert.deepEqual(device.retainedBytes.atlasPeak, retainedBytes.atlasPeak);
  const missing = resources(first + atlas + " metal_bytes=1", second + next);
  assert.equal(missing.retainedBytes.metalPeak, null);
  assert.deepEqual(missing.retainedBytes.atlasPeak, retainedBytes.atlasPeak);
  assert.deepEqual(resources(first + " metal_bytes=0").retainedBytes.metalPeak, {
    selection: 1, bytes: 0, logicalBytes: 87, atlasBytes: null,
  });
  for (const value of ["-1", "0.5", "9007199254740992", "NaN"]) {
    assert.throws(() => resources(first, second + " metal_bytes=" + value), /metal_bytes/);
  }
  const none = resources(first + " atlas_images=0 atlas_textures=0 atlas_bytes=0");
  assert.equal(none.retainedBytes.atlasPeak.bytes, 0);
  for (const incomplete of [[first, second + next], [first + atlas, second + " atlas_bytes=0"]]) {
    const partial = resources(...incomplete).retainedBytes;
    assert.equal(partial.atlasPeak, null);
    assert.equal(partial.peak.total, 112);
  }
  for (const bad of ["atlas_images=-1", "atlas_textures=1.5", "atlas_bytes=9007199254740992", "atlas_bytes=NaN"]) {
    assert.throws(() => resources(first, second + " " + bad), /atlas/);
  }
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

test("keeps artifact hits distinct from decoded preview reuse for each selection and process", () => {
  const trace = [
    "preview_trace us=1 event=request id=loupe-1 level=Full",
    "preview_trace us=2 event=hit id=loupe-1 job=20",
    "preview_trace us=3 event=request id=full-1 level=Full",
    "preview_trace us=4 event=enqueue id=full-1 job=21",
    "preview_trace us=5 event=request id=loupe-2 level=Full",
    "preview_trace us=6 event=join_active id=loupe-2 job=22",
    "preview_trace us=7 event=request id=loupe-3 level=Full",
    "preview_trace us=8 event=request id=loupe-3 level=Full",
    "preview_trace us=9 event=hit id=loupe-3 job=23",
    "preview_trace us=10 event=enqueue id=loupe-4 job=24",
    "preview_trace dropped=0",
  ];
  const recorded = [log, "sample=1 preview_reused=false", "sample=2 preview_reused=true",
    "sample=3 preview_reused=false", "sample=3 preview_reused=true", ...trace].join("\n");
  const summary = gpuiZoomReport([recorded, recorded.replace("dropped=0", "dropped=1")]);
  assert.equal(summary.byLoupeRequest.hit.count, 1);
  assert.equal(summary.byLoupeRequest.join_active.viewport.max, 70);
  assert.equal(summary.byLoupeRequest.unknown.count, 6);
  assert.equal(summary.byPreview.reused.count, 2);
  assert.equal(summary.byPreview.unknown.count, 4);
  assert.equal(summary.sessions[0].first.preview, "notReused");
  assert.equal(summary.sessions[0].first.loupeRequest, "hit");
  const win = JSON.parse(windowReport);
  win.samples[1].trace = trace;
  win.samples[1].measurements.push({ sample: 1, preview_reused: "true" });
  const report = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(report.sessions[0].first.loupeRequest, "unknown");
  assert.equal(report.sessions[1].first.preview, "reused");
  assert.equal(report.byLoupeRequest.hit.count, 1);
});

test("compares preview reuse within one format and planned zoom delay", () => {
  const win = JSON.parse(windowReport);
  win.files = ["a.jpg", "b.nef", "c.jpg", "d.jpg"];
  for (const sample of win.samples) {
    const reused = sample.run === 1;
    const input = sample.measurements.find(row => row.delay_ms === 0);
    Object.assign(input, { base: String(reused), focus_ready: String(reused), viewport_ready: "false" });
    sample.measurements.find(row => row.focus_proxy_ms).focus_proxy_ms = reused ? 10 : 20;
    sample.measurements.push({ sample: 1, preview_reused: String(reused) });
  }
  const report = gpuiZoomReport([JSON.stringify(win)]);
  const first = report.byFormatAndDelay["JPG/0"];
  assert.equal(first.count, 2);
  assert.equal(first.byPreview.reused.responseWithBase.count, 1);
  assert.equal(first.byPreview.reused.responseWithoutBase, null);
  assert.equal(first.byPreview.reused.focus.p50, 10);
  assert.equal(first.byPreview.reused.focusReadyRate, 1);
  assert.equal(first.byPreview.reused.viewportReadyRate, 0);
  assert.equal(first.byPreview.notReused.focus.p95, 20);
  assert.equal(first.byPreview.notReused.responseWithoutBase.count, 1);
  assert.equal(report.byFormatAndDelay["JPG/150"].byPreview.unknown.count, 2);
  assert.equal(report.byFormatAndDelay["NEF/50"].byPreview.unknown.count, 2);
});

test("splits raw zoom delays without treating duplicate or missing samples as misses", () => {
  const raw = [log, "sample=1 preview_reused=false", "sample=1 preview_reused=true",
    "sample=2 preview_reused=true"].join("\n");
  const report = gpuiZoomReport([raw, log]);
  assert.equal(report.byFormatAndDelay, null);
  assert.deepEqual(Object.keys(report.byDelay[0].byPreview), ["unknown"]);
  assert.equal(report.byDelay[0].byPreview.unknown.count, 2);
  assert.equal(report.byDelay[50].byPreview.reused.viewport.p95, 70);
  assert.equal(report.byDelay[50].byPreview.unknown.count, 1);
});

test("compares prepared and in-flight Full delivery within a format and delay", () => {
  const win = JSON.parse(windowReport);
  win.files[1] = "b.jpg";
  const [hit, join] = win.samples;
  hit.measurements.push({ selection: 2, predecoded: "hit" }, { selection: 2, original: "shared" });
  join.measurements.push({ selection: 1, neighbor: 0, decode_us: 40000, current: "false", handed_to: 2 },
    { selection: 2, predecoded: "joined" });
  for (const sample of win.samples) {
    sample.trace = [stage(2, 100, "Selected"), stage(2, 51100, "ZoomInput"),
      stage(2, sample === hit ? 121200 : 124300, "FullMerged"), "preview_trace dropped=0"];
  }
  const report = gpuiZoomReport([JSON.stringify(win)]);
  const bySource = report.byFormatAndDelay["JPG/50"].byPredecode;
  assert.deepEqual(report.byDelay[50].byPredecode, bySource);
  assert.equal(bySource.hit.count, 1);
  assert.equal(bySource.hit.selectedToFullMergedMs.p50, 121.1);
  assert.equal(bySource.hit.zoomInputToFullMergedMs.p50, 70.1);
  assert.equal(bySource.joined.zoomInputToFullMergedMs.p50, 73.2);
  assert.equal(bySource.joined.viewport.p50, 70);
  assert.equal(report.total.zoomInputToFullMergedMs.count, 2);
  assert.equal(report.byDelay[0].byPredecode, null);
});

test("preserves unknown predecode status and never imputes time to a missing or earlier merge", () => {
  const hit = "selection=4 predecoded=hit";
  const trace = [stage(4, 100, "Selected"), stage(4, 500100, "ZoomInput"), stage(4, 200100, "FullMerged")];
  const footer = "preview_trace dropped=0";
  const report = gpuiZoomReport([[log, hit, ...trace, footer].join("\n"), log,
    [log, "selection=4 predecoded=joined"].join("\n")]);
  const groups = report.byDelay[500].byPredecode;
  assert.equal(groups.unknown.count, 1);
  assert.equal(groups.unconfirmedJoin.count, 1);
  assert.equal(groups.hit.fullReadyRate, 1);
  assert.equal(groups.hit.selectedToFullMergedMs.p50, 200);
  assert.equal(report.total.zoomInputToFullMergedMs, null);
  for (const extra of [[trace[2], footer], ["preview_trace dropped=1"], []]) {
    const partial = gpuiZoomReport([[log, hit, ...trace, ...extra].join("\n")]);
    assert.equal(partial.total.selectedToFullMergedMs, null);
    assert.equal(partial.byDelay[500].byPredecode.hit.count, 1);
  }
  const early = [stage(2, 100, "Selected"), stage(2, 51100, "ZoomInput"), stage(2, 50000, "FullMerged")];
  const late = stage(2, 121200, "FullMerged");
  for (const events of [early, [...early, late], [late], [early[1], late, early[1]]]) {
    const partial = gpuiZoomReport([[log, ...events, footer].join("\n")]);
    assert.equal(partial.total.zoomInputToFullMergedMs, null);
  }
});

test("attributes late neighbor conversions to the originating input without inferring a hit", () => {
  const decode = "selection=1 neighbor=0 decode_us=141225 source_bytes=123 pixel_bytes=0 current=false";
  const second = "selection=1 neighbor=1 decode_us=375 source_bytes=27 pixel_bytes=48 current=true";
  const recorded = [log, "selection=2 neighbor=0 plan=Full", decode, second].join("\n");
  const report = gpuiZoomReport([recorded, log]);
  assert.deepEqual(report.byDelay[0].neighborWork.superseded, {
    count: 1, elapsedMs: 141.225, sourceBytes: 123, pixelBytes: 0,
    decodeMs: { count: 1, p50: 141.225, p95: 141.225, max: 141.225 },
  });
  assert.equal(report.total.neighborWork.current.pixelBytes, 48);
  assert.equal(report.total.predecodedHitCount, null);
  assert.equal(report.byDelay[50].neighborWork, null);
  assert.equal(report.sessions[0].first.neighborDecodes.length, 2);
  assert.equal(report.sessions[1].first.neighborDecodes.length, 0);
  const legacy = gpuiZoomReport([recorded.replace("source_bytes=123 ", "")]);
  assert.equal(legacy.total.neighborWork.superseded.sourceBytes, null);
  assert.throws(() => gpuiZoomReport([recorded + "\n" + decode]), /Duplicate neighbor/);
  assert.throws(() => gpuiZoomReport([recorded.replace("source_bytes=123", "source_bytes=-7")]), /bytes/);
  assert.throws(() => gpuiZoomReport([recorded.replace("current=true", "current=?")]), /Invalid neighbor/);
  const window = JSON.parse(windowReport);
  for (const sample of window.samples) sample.measurements.unshift({
    selection: 1, neighbor: 0, decode_us: 123, source_bytes: 50, pixel_bytes: 0, current: "false",
  });
  const work = gpuiZoomReport([JSON.stringify(window)]).total.neighborWork;
  assert.equal(work.superseded.elapsedMs, 0.246);
  assert.equal(work.superseded.sourceBytes, 100);
});

test("reports simultaneous neighbor preparation capacities even on cancellation", () => {
  const decode = "selection=1 neighbor=0 decode_us=75 source_bytes=27 pixel_bytes=48 current=true";
  const ready = decode + " prepare_encoded_bytes=32 prepare_rgb_bytes=40 prepare_bgra_bytes=48 prepare_status=complete";
  const partial = ready.replace("pixel_bytes=48", "pixel_bytes=0").replace("complete", "cancelled");
  const read = (line, scenario = "zoom") => gpuiZoomReport([
    [scenario === "zoom" ? log : rapidLog, line].join("\n"),
  ], scenario).sessions[0].resources.neighborPreparations?.[0];
  assert.equal(read(decode), undefined);
  const sample = { selection: 1, rank: 0, status: "complete", encodedBytes: 32,
    rgbBytes: 40, bgraBytes: 48, totalBytes: 120 };
  assert.deepEqual(read(ready), sample);
  assert.deepEqual(read(ready, "rapid"), sample);
  const released = ready.replace("encoded_bytes=32", "encoded_bytes=0");
  assert.deepEqual(read(released), { ...sample, encodedBytes: 0, totalBytes: 88 });
  assert.throws(() => read(released.replace("neighbor=0", "neighbor=1")), /Invalid neighbor preparation/);
  for (const status of ["cancelled", "skipped", "error"]) {
    assert.deepEqual(read(partial.replace("cancelled", status)), { ...sample, status });
  }
  assert.throws(() => read(ready + " handed_to=2"), /Invalid neighbor preparation/);
  assert.throws(() => read(ready.replace("complete", "unknown")), /Invalid neighbor preparation/);
  for (const [from, to] of [["32", "26"], ["32", "-1"], ["40", "0"], ["=40", "=9007199254740991"],
    ["prepare_bgra_bytes=48 ", ""], ["pixel_bytes=48", "pixel_bytes=44"], ["complete", "skipped"]]) {
    assert.throws(() => read(ready.replace(from, to)), /Invalid neighbor preparation/);
  }
});

test("pairs a live neighbor transfer with its Full consumer without counting a cache hit or wasted work", () => {
  const sent = "selection=1 neighbor=0 decode_us=141225 source_bytes=123 pixel_bytes=0 current=false handed_to=2";
  const received = "selection=2 predecoded=joined";
  const abandoned = "selection=2 neighbor=0 decode_us=370 current=false";
  const report = gpuiZoomReport([[received, log, sent, abandoned].join("\n")]);
  assert.equal(report.total.predecodedHitCount, null);
  assert.equal(report.byDelay[0].predecodedJoinedCount, null);
  assert.equal(report.byDelay[50].predecodedJoinedCount, 1);
  assert.equal(report.sessions[0].first.neighborDecodes[0].handedTo, 2);
  assert.equal(report.sessions[0].slowestViewport.predecodedJoin, "confirmed");
  assert.equal(report.byDelay[0].neighborWork.handedOff.elapsedMs, 141.225);
  assert.equal(report.total.neighborWork.handedOff.sourceBytes, 123);
  assert.equal(report.total.neighborWork.superseded.elapsedMs, 0.37);
  assert.equal(report.total.neighborWork.unconfirmed, null);
  for (const extra of [sent.replace("neighbor=0", "neighbor=1"), received, "selection=2 predecoded=hit"]) {
    assert.throws(() => gpuiZoomReport([[log, sent, received, extra].join("\n")]), /neighbor/);
  }
  for (const target of ["1", "5", "?"]) {
    assert.throws(() => gpuiZoomReport([log + "\n" + sent.replace("handed_to=2", "handed_to=" + target)]), /handoff/);
  }
});

test("links a middle selection to its confirmed decoder even if the consumer logs first", () => {
  const sent = "selection=1 neighbor=0 decode_us=478611 current=false handed_to=3";
  const received = "selection=3 predecoded=joined";
  const trace = [log, stage(3, 100, "Selected"), stage(3, 120, "FullBytesReady"),
    stage(3, 391244, "FullPixelsReady"), "preview_trace dropped=0"];
  const { sessions } = gpuiZoomReport([[received, sent], [sent], [received]].map(events =>
    [...events, ...trace].join("\n")));
  const { timeline } = sessions[0];
  assert.deepEqual(timeline[2].handedOffFrom, { selection: 1, rank: 0, decodeUs: 478611 });
  assert.equal(timeline[2].artifact.bytesToPixelsMs, 391.124);
  assert.equal(timeline[2].artifact.decodeMs, null);
  assert.equal(timeline[1].handedOffFrom, undefined);
  for (const session of sessions.slice(1)) assert.equal(session.timeline[2].handedOffFrom, undefined);
});

test("keeps unpaired handoffs separate across window processes and preserves old decode records", () => {
  const win = JSON.parse(windowReport);
  const decode = { selection: 1, neighbor: 0, decode_us: 200, current: "false" };
  win.samples[0].measurements.push({ ...decode, handed_to: 2 });
  win.samples[1].measurements.push(decode, { selection: 2, predecoded: "joined" });
  const report = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(report.total.predecodedJoinedCount, null);
  assert.equal(report.total.unconfirmedJoinCount, 1);
  assert.equal(report.total.neighborWork.handedOff, null);
  assert.equal(report.total.neighborWork.unconfirmed.count, 2);
  assert.equal(report.total.neighborWork.superseded.count, 0);
  assert.equal(report.sessions[1].slowestViewport.predecodedJoin, "unconfirmed");
  win.samples[1].measurements.pop();
  const legacy = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(legacy.total.neighborWork.superseded.count, 1);
  assert.equal(legacy.total.neighborWork.unconfirmed.count, 1);
  assert.equal(legacy.total.unconfirmedJoinCount, null);
});

test("counts consumed predecoded Full pixels once per selection, independently of preview reuse", () => {
  const recorded = [
    "selection=1 neighbor=0 decode_us=500 current=true", "sample=1 preview_reused=true",
    "selection=4 predecoded=hit", "selection=4 predecoded=hit", "sample=4 preview_reused=false", log,
  ].join("\n");
  const report = gpuiZoomReport([recorded, "predecoded=hit\n" + log]);
  assert.equal(report.total.predecodedHitCount, 1);
  assert.equal(report.byDelay[500].predecodedHitCount, 1);
  assert.equal(report.byPreview.reused.predecodedHitCount, null);
  const [current, legacy] = report.sessions;
  assert.equal(current.first.predecodedHit, null);
  assert.equal(current.last.selection, 4);
  assert.equal(current.last.predecodedHit, true);
  assert.equal(current.last.preview, "notReused");
  assert.equal(legacy.last.predecodedHit, null);
  assert.equal(legacy.last.run, 2);
});

test("attributes window hits to their own process and keeps both endpoints of a single selection", () => {
  const win = JSON.parse(windowReport);
  win.files = win.files.slice(0, 1);
  for (const sample of win.samples) {
    sample.measurements = [{ predecoded: "hit" }, ...measurements.slice(0, 5), { leases: 0, reads: 0 }];
  }
  win.samples[1].measurements[0].selection = 1;
  const report = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(report.total.predecodedHitCount, 1);
  assert.equal(report.sessions[0].first.predecodedHit, null);
  assert.equal(report.sessions[1].first.predecodedHit, true);
  for (const session of report.sessions) assert.deepEqual(session.first, session.last);
});

test("pairs only unique Core request timestamps and counts positive sharing evidence per selection", () => {
  const recorded = [
    log, "selection=1 original=shared", "selection=1 original=shared", "selection=3 original=shared",
    "preview_trace us=69 event=request id=loupe-1 level=Full",
    "preview_trace us=94617 event=request id=full-1 level=Full",
    "preview_trace us=95000 event=request id=loupe-2 level=Preview",
    "preview_trace us=95000 event=request id=full-2 level=Full",
    "preview_trace us=96000 event=request id=loupe-3 level=Full",
    "preview_trace us=97000 event=request id=full-3 level=Full",
    "preview_trace us=98000 event=request id=full-3 level=Full",
    "preview_trace us=99000 event=request id=loupe-4 level=Preview",
    "preview_trace us=99500 event=heif_request id=full-4 purpose=Selected",
    "preview_trace us=99900 event=request id=full-4 level=Full",
    "preview_trace dropped=0",
  ].join("\n");
  const report = gpuiZoomReport([recorded]);
  assert.deepEqual(report.total.loupeToFullRequestMs, { count: 2, p50: 0, p95: 94.548, max: 94.548 });
  assert.equal(report.total.originalSharedCount, 2);
  assert.equal(report.sessions[0].first.originalShared, true);
  assert.equal(report.sessions[0].first.loupeToFullRequestMs, 94.548);
  assert.equal(report.sessions[0].slowestViewport.originalShared, null);
  assert.equal(report.byDelay[50].originalSharedCount, null);
  const dropped = gpuiZoomReport([recorded.replace("dropped=0", "dropped=1")]);
  assert.equal(dropped.total.loupeToFullRequestMs, null);
  assert.equal(dropped.total.originalSharedCount, 2);
});

test("does not pair across window processes or turn absent markers into zeros", () => {
  const win = JSON.parse(windowReport);
  win.samples[0].trace = ["preview_trace us=1 event=request id=loupe-1", "preview_trace dropped=0"];
  win.samples[1].trace = ["preview_trace us=40 event=request id=full-1",
    "preview_trace us=50 event=request id=loupe-2", "preview_trace us=49 event=request id=full-2",
    "preview_trace dropped=0"];
  win.samples[1].measurements.push({ selection: 1, original: "shared" });
  const report = gpuiZoomReport([JSON.stringify(win)]);
  assert.equal(report.total.loupeToFullRequestMs, null);
  assert.equal(report.total.originalSharedCount, 1);
  assert.equal(report.sessions[0].first.originalShared, null);
  assert.equal(report.sessions[1].first.originalShared, true);
  assert.equal(gpuiZoomReport([log]).total.originalSharedCount, null);
});

function stage(selection, us, name) {
  return `preview_trace us=${us} event=loupe_stage id=full-${selection} stage=${name}`;
}

test("samples one compressed input and separately accounts for input and source at handoff", () => {
  const read = (...entries) => gpuiZoomReport([[log, ...entries, "preview_trace dropped=0"].join("\n")])
    .sessions[0].resources.retainedBytes;
  const frame = (id, us, grid) =>
    `offscreen=${id} recent=1 neighbors=2 grid=${grid} photo=4 tiles=5 interim=6 trace_us=${us}`;
  const input = (id, storage, bytes) => [stage(id, 10, "Selected"), `preview_trace us=12 event=request id=full-${id}`,
    stage(id, 15, id === 1 ? "FullValidationStarted" : "FullReadStarted"), stage(id, 20, "FullBytesReady"),
    stage(id, 40, `FullPixelsReady storage=${storage} input_bytes=${bytes} pixel_bytes=100`),
    stage(id, 50, "FullTilesSent"), stage(id, 60, "SelectionEnded")];
  const shared = input(1, "Transposed", 30);
  const busy = "offscreen=1 warm_busy=true grid=9999 photo=0 tiles=0 interim=0 trace_us=30";
  const first = read(...shared, stage(1, 24, "FullDecodeStarted"), busy, frame(1, 22, 8), frame(1, 33, 4),
    frame(1, 45, 100), ...input(2, "Rgba", 50), frame(2, 50, 999), frame(3, 22, 200));
  assert.deepEqual(first.inputOverlapPeak, {
    selection: 1, traceUs: 22, inputBytes: 30, logicalBytes: 26, total: 56,
  });
  assert.deepEqual(first.inputHandoff, {
    count: 2, peak: { selection: 2, storage: "Rgba", inputBytes: 50, sourceBytes: 100, total: 150 },
  });
  assert.equal(first.sourceOverlapPeak.total, 218);
  const prepared = read(...input(2, "Tiles", 60), frame(2, 21, 1));
  assert.equal(prepared.inputOverlapPeak.total, 79);
  assert.ok(!("inputHandoff" in prepared));
  const unavailable = read(...shared, busy);
  assert.equal(unavailable.inputOverlapPeak, null);
  assert.equal(unavailable.inputHandoff.peak.total, 130);
  for (const us of [19, 20, 40, 41]) assert.equal(read(...shared, frame(1, us, 2)).inputOverlapPeak, null);
  assert.equal(read(...shared, frame(1, 30, 1), frame(1, 31, 2).replace(" trace_us=31", "")).inputOverlapPeak, null);
});

test("rejects incomplete, ambiguous or out-of-order Full input lifetimes", () => {
  const read = (...entries) => gpuiZoomReport([[log, ...entries, "preview_trace dropped=0",
    "offscreen=1 recent=1 neighbors=2 grid=300 photo=4 tiles=5 interim=6 trace_us=25"].join("\n")])
    .sessions[0].resources.retainedBytes;
  const request = "preview_trace us=12 event=request id=full-1";
  const events = [stage(1, 10, "Selected"), request, stage(1, 15, "FullReadStarted"),
    stage(1, 20, "FullBytesReady"), stage(1, 30, "FullPixelsReady storage=Rgb input_bytes=12 pixel_bytes=30"),
    stage(1, 60, "SelectionEnded")];
  assert.equal(read(...events).inputOverlapPeak.total, 330);
  const absent = rows => {
    const sample = read(...rows);
    assert.ok(!("inputOverlapPeak" in sample));
    assert.ok(!("inputHandoff" in sample));
  };
  for (const event of events) {
    absent(events.filter(entry => entry !== event));
    absent([...events, event]);
  }
  for (const extra of [stage(1, 15, "FullValidationStarted"), stage(1, 19, "FullDecodeStarted"),
    stage(1, 30, "FullDecodeStarted"), stage(1, 15, "PageSourceReady"), stage(1, 15, "PageSourceMerged"),
    "preview_trace us=17 event=loupe_region id=full-1 revision=1 stage=Requested",
    request.replace("request", "heif_request"), "preview_trace dropped=1"]) absent([...events, extra]);
  for (const [from, to] of [["us=12 ", "us=16 "], ["us=20 ", "us=30 "], ["us=60 ", "us=29 "],
    ["event=request", "event=heif_request"], ["input_bytes=12", "input_bytes=0"]]) {
    absent(events.map(entry => entry.replace(from, to)));
  }
  const sized = bytes => read(...events.map(entry => entry.replace("input_bytes=12", `input_bytes=${bytes}`)));
  assert.throws(() => sized(Number.MAX_SAFE_INTEGER), /input handoff bytes/);
  assert.throws(() => sized(Number.MAX_SAFE_INTEGER - 40), /input overlap bytes/);
});

test("adds only the selected worker's live source to pixels held in the same frame", () => {
  const frame = (id, us, tiles) =>
    `offscreen=${id} recent=10 neighbors=20 grid=5 photo=25 tiles=${tiles} interim=0 trace_us=${us}`;
  const source = (id, storage, bytes) => [stage(id, 100, "Selected"),
    stage(id, 200, `FullPixelsReady storage=${storage} input_bytes=2000 pixel_bytes=${bytes}`),
    stage(id, 500, "FullTilesSent"), stage(id, 600, "SelectionEnded")];
  const raw = [...source(1, "Rgb", 150), frame(1, 250, 8), frame(1, 400, 40), frame(1, 550, 200),
    ...source(2, "Tiles", 300), frame(2, 350, 200),
    ...source(3, "Rgba", 100), frame(3, 300, 60), "preview_trace dropped=0", log].join("\n");
  const read = text => gpuiZoomReport([text]).sessions[0].resources.retainedBytes;
  const report = read(raw);
  assert.equal(report.peak.total, 260);
  assert.deepEqual(report.sourceOverlapPeak, {
    selection: 1, traceUs: 400, storage: "Rgb", sourceBytes: 150, logicalBytes: 100, tiles: 40, total: 250,
  });
  assert.equal(read(raw.replace("=Rgb ", "=Transposed ")).sourceOverlapPeak.storage, "Transposed");
  assert.equal(read(raw.replace("=Rgb ", "=Tiles ")).sourceOverlapPeak.storage, "Rgba");
  assert.equal(read(raw.replace("dropped=0", "dropped=1")).sourceOverlapPeak, null);
  assert.equal(read(raw.replace(" trace_us=250", "")).sourceOverlapPeak, null);
  assert.throws(() => read(raw.replace("trace_us=400", "trace_us=-1")), /trace_us/);
  assert.throws(() => read(raw.replace("pixel_bytes=150", "pixel_bytes=9007199254740991")), /bytes/);
});

test("requires the complete source lifetime and excludes ambiguous microsecond boundaries", () => {
  const ready = stage(1, 20, "FullPixelsReady storage=Rgb input_bytes=12 pixel_bytes=30");
  const sent = stage(1, 40, "FullTilesSent");
  const peak = (us, events, id = 1) => gpuiZoomReport([[log, stage(1, 10, "Selected"),
    ...events, stage(1, 60, "SelectionEnded"), "preview_trace dropped=0",
    `offscreen=${id} recent=1 neighbors=2 grid=3 photo=4 tiles=5 interim=0 trace_us=${us}`]
    .join("\n")]).sessions[0].resources.retainedBytes.sourceOverlapPeak;
  assert.equal(peak(30, [sent, ready]).total, 45);
  for (const us of [19, 20, 40, 41]) assert.equal(peak(us, [ready, sent]), null);
  for (const incomplete of [[ready], [sent], [ready, ready, sent], [ready, sent, sent]]) {
    assert.equal(peak(30, incomplete), null);
  }
  assert.equal(peak(30, [ready, sent], 2), null);
});

test("reports only a valid post-send queue sample for the originating selection", () => {
  const queue = "preview_trace us=160 event=loupe_tile_queue id=full-1 slots=6 sent=8 peak_bytes=4198400 tiles_at_peak=2 last_bytes=4096 last_tiles=1";
  const report = (rows, dropped = 0) => gpuiZoomReport([[log, stage(1, 100, "Selected"),
    stage(1, 140, "SelectionEnded"), stage(2, 150, "Selected"), ...rows,
    stage(1, 200, "FullWorkerEnded"), `preview_trace dropped=${dropped}`].join("\n")]).sessions[0].timeline;
  const [first, next] = report([queue]);
  assert.deepEqual(first.tileQueue, {
    slots: 6, sent: 8, peakBytes: 4198400, tilesAtPeak: 2, lastBytes: 4096, lastTiles: 1,
  });
  assert.equal(next.tileQueue, undefined);
  const small = queue.replace("slots=6", "slots=24").replace("tiles_at_peak=2", "tiles_at_peak=5")
    .replace("last_bytes=4096 last_tiles=1", "last_bytes=0 last_tiles=0");
  assert.equal(report([small])[0].tileQueue.lastBytes, 0);
  assert.equal(report([queue, queue])[0].tileQueue, undefined);
  assert.equal(report([])[0].tileQueue, undefined);
  assert.equal(report([queue], 1), null);
  for (const [from, to] of [
    ["us=160", "us=50"], ["us=160", "us=220"], ["slots=6", "slots=24"],
    ["sent=8", "sent=1"], ["tiles_at_peak=2", "tiles_at_peak=7"],
    ["4198400", "9007199254740993"], ["4198400", "4198401"],
    ["last_bytes=4096", "last_bytes=4198404"], ["last_tiles=1", "last_tiles=0"],
  ]) assert.equal(report([queue.replace(from, to)])[0].tileQueue, undefined, from);
});

test("separates pre-send capacity from post-send payload and keeps a cancelled first tile", () => {
  const queue = "preview_trace us=160 event=loupe_tile_queue id=full-1 slots=6 sent=6 peak_bytes=25165824 tiles_at_peak=6 last_bytes=25165824 last_tiles=6 queued_capacity=25165824 queued_tiles=6 worker_capacity=4194432";
  const report = row => gpuiZoomReport([[log, stage(1, 100, "Selected"), row,
    stage(1, 200, "FullWorkerEnded"), "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0].tileQueue;
  const peak = report(queue);
  assert.equal(peak.peakBytes, 25165824);
  assert.deepEqual(peak.beforeSend, {
    queuedCapacity: 25165824, queuedTiles: 6, workerCapacity: 4194432, totalCapacity: 29360256,
  });
  const cancelled = queue.replaceAll("=25165824", "=0").replaceAll("=6 ", "=0 ").replace("slots=0", "slots=6");
  assert.equal(report(cancelled).sent, 0);
  assert.equal(report(cancelled).beforeSend.totalCapacity, 4194432);
  for (const [from, to] of [["queued_tiles=6", "queued_tiles=7"], ["queued_capacity=25165824", "queued_capacity=20"],
    ["4194432", "0"], ["4194432", "9007199254740991"], [" queued_tiles=6", ""]]) {
    assert.equal(report(queue.replace(from, to)), undefined);
  }
  assert.equal(report(cancelled.replace("queued_capacity=0", "queued_capacity=4")), undefined);
});

test("counts the source and copied tiles together when delivery finishes between two frames", () => {
  const frame = (id, us, tiles) =>
    `offscreen=${id} recent=7 neighbors=6 grid=5 photo=4 tiles=${tiles} interim=0 trace_us=${us}`;
  const source = (id, storage, bytes) => [stage(id, 10, "Selected"),
    stage(id, 20, `FullPixelsReady storage=${storage} input_bytes=2000 pixel_bytes=${bytes}`),
    stage(id, 30, "FullTilesSent"), stage(id, 40, "FullMerged"), stage(id, 60, "SelectionEnded")];
  const read = (...entries) => gpuiZoomReport([[log, ...entries, "preview_trace dropped=0"].join("\n")])
    .sessions[0].resources.retainedBytes;
  const events = source(1, "Transposed", 90);
  const result = read(...events, frame(1, 15, 0), frame(1, 45, 120), frame(1, 55, 120),
    ...source(2, "Rgba", 100), frame(2, 45, 100),
    ...source(3, "Tiles", 300), frame(3, 45, 300));
  assert.equal(result.sourceOverlapPeak, null);
  assert.deepEqual(result.delivery, {
    count: 2, peak: { selection: 1, storage: "Transposed", sourceBytes: 90, tiles: 120, total: 210 },
  });

  const valid = frame(1, 45, 120);
  const busy = valid.replace("recent=7 neighbors=6", "warm_busy=true");
  assert.deepEqual(read(...events, busy).delivery, read(...events, valid).delivery);
  assert.equal(read(...events, valid, busy.replace("tiles=120", "tiles=0")).delivery, null);
  const tied = events.map(e => e.replace("us=30 ", "us=40 "));
  assert.equal(read(...tied, valid).delivery.peak.total, 210);
  assert.throws(() => read(...source(1, "Rgb", Number.MAX_SAFE_INTEGER), valid), /delivery bytes/);
  for (const event of events) {
    assert.equal(read(...events.filter(e => e !== event), valid).delivery, null);
    assert.equal(read(...events, event, valid).delivery, null);
  }
  for (const invalid of [[frame(1, 40, 120)], [frame(1, 60, 120)], [frame(2, 45, 120)],
    [frame(1, 45, 0)], [valid, frame(1, 55, 124)], [valid, valid.replace(" trace_us=45", "")],
    [valid, stage(1, 20, "PageSourceReady")],
    [valid, "preview_trace us=15 event=heif_request id=full-1"], [valid, "preview_trace dropped=1"]]) {
    assert.equal(read(...events, ...invalid).delivery, null);
  }
  assert.equal(read(...events.map(e => e.replace("us=30 ", "us=41 ")), valid).delivery, null);
});

test("separates Full file reads, selected host decoding, tile delivery and work after leaving", () => {
  const trace = [
    stage(1, 1000, "Selected"), stage(1, 1100, "FullReadStarted"), stage(1, 2100, "FullBytesReady"),
    stage(1, 2200, "FullDecodeStarted"), stage(1, 5200, "FullPixelsReady storage=Rgb input_bytes=123 pixel_bytes=456"),
    stage(1, 5400, "FirstTileSent"), stage(1, 5500, "FirstTileMerged"),
    stage(1, 6400, "FullTilesSent"), stage(1, 6600, "FullMerged"), stage(1, 6500, "FullWorkerEnded"),
    stage(1, 7000, "SelectionEnded"),
    stage(2, 8000, "Selected"), stage(2, 8200, "FullValidationStarted"), stage(2, 8210, "FullBytesReady"),
    stage(2, 8700, "FullPixelsReady storage=Tiles input_bytes=300 pixel_bytes=400"),
    stage(2, 9000, "SelectionEnded"), stage(2, 12000, "FullWorkerEnded"),
    stage(3, 13000, "Selected"), stage(3, 15000, "FullWorkerEnded"),
  ];
  const [selected, cached, other] = gpuiZoomReport([[log, ...trace, "preview_trace dropped=0"].join("\n")])
    .sessions[0].timeline;
  assert.equal(selected.stagesMs.selectionEnded, 6);
  assert.equal(selected.stagesMs.fullWorkerEnded, 5.5);
  assert.equal(selected.fullWorkerAfterLeaveMs, 0);
  assert.deepEqual(selected.artifact, {
    input: "read", inputAtMs: 0.1, inputMs: 1, bytesReadyAtMs: 1.1, decodeAtMs: 1.2,
    decodeMs: 3, bytesToPixelsMs: 3.1, pixelsAtMs: 4.2, storage: "Rgb", inputBytes: 123, pixelBytes: 456,
    firstTileSentAtMs: 4.4, firstTileHandoffMs: 0.1, allTilesSentAtMs: 5.4, tileDeliveryMs: 1.2,
    finalHandoffMs: 0.2,
  });
  assert.equal(cached.artifact.input, "shared");
  assert.equal(cached.artifact.inputMs, 0.01);
  assert.equal(cached.artifact.storage, "Tiles");
  assert.equal(cached.artifact.decodeMs, null);
  assert.equal(cached.artifact.bytesToPixelsMs, 0.49);
  assert.equal(cached.artifact.tileDeliveryMs, null);
  assert.equal(cached.fullWorkerAfterLeaveMs, 3);
  assert.equal(other.artifact, undefined);
  assert.equal(other.fullWorkerAfterLeaveMs, null);
});

test("records centered tile groups independently of the first visible tile and display callbacks", () => {
  const focus = stage(1, 150, "CenteredFocusSent");
  const viewport = stage(1, 180, "CenteredViewportSent");
  const all = stage(1, 210, "FullTilesSent");
  const report = (...events) => gpuiZoomReport([[log, stage(1, 10, "Selected"),
    stage(1, 80, "FullPixelsReady"), stage(1, 100, "FirstTileSent"),
    stage(1, 120, "FirstZoomTileLayer"), ...events,
    "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0].artifact;
  assert.equal(report(all).centered, undefined);
  assert.deepEqual(report(focus, viewport, all).centered, { focusSentAtMs: 0.14, viewportSentAtMs: 0.17 });
  assert.deepEqual(report(focus).centered, { focusSentAtMs: 0.14, viewportSentAtMs: null });
  assert.equal(report(focus, stage(1, 150, "CenteredViewportSent"), all).centered.viewportSentAtMs, 0.14);
  for (const invalid of [[focus, focus, viewport], [viewport, all], [focus, all],
    [stage(1, 90, "CenteredFocusSent"), viewport], [focus, stage(1, 140, "CenteredViewportSent")],
    [focus, viewport, stage(1, 170, "FullTilesSent")]]) {
    assert.equal(report(...invalid).centered, null);
  }
});

test("never infers artifact memory or durations from duplicate, incomplete or conflicting stages", () => {
  const ready = "FullPixelsReady storage=Transposed input_bytes=123 pixel_bytes=456";
  const report = (extra, pixels = ready) => gpuiZoomReport([[log, stage(1, 10, "Selected"),
    stage(1, 50, "FullReadStarted"), stage(1, 100, "FullBytesReady"), stage(1, 200, "FullDecodeStarted"),
    stage(1, 300, pixels), stage(1, 430, "FirstTileSent"), stage(1, 400, "FirstTileMerged"),
    ...extra, "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0].artifact;
  const valid = report([]);
  assert.equal(valid.storage, "Transposed");
  assert.equal(valid.firstTileHandoffMs, null);
  assert.equal(valid.finalHandoffMs, null);
  assert.equal(report([stage(1, 70, "FullValidationStarted")]).inputMs, null);
  assert.equal(report([stage(1, 240, "FullDecodeStarted")]).decodeMs, null);
  assert.equal(report([stage(1, 310, ready)]).pixelBytes, null);
  assert.equal(report([stage(1, 310, ready)]).decodeMs, null);
  assert.equal(report([stage(1, 299, "FullTilesSent")]).tileDeliveryMs, null);
  for (const bad of [ready.replace("123", "0"), ready.replace("456", "-1"),
    ready.replace("123", "1.5"), ready.replace("456", "9007199254740992"),
    ready.replace("Transposed", "unknown"), ready + " input_bytes=9"]) {
    assert.equal(report([], bad).pixelBytes, null);
  }
});

test("joins GPUI requests to the right producer and follows both addresses of a RAW upgrade", () => {
  const event = (us, fields) => `preview_trace us=${us} event=${fields}`;
  const trace = [
    event(1, "lease_begin"), stage(1, 10, "Selected"),
    event(20, "request id=loupe-1 level=Full priority=Loupe"),
    event(35, "enqueue id=loupe-1 job=1 queued_us=30"),
    event(45, "start job=1 level=Full"),
    event(65, "media_return job=1 source_us=Some(49) decode_us=Some(50) serial=Some(5)"),
    event(70, "end job=1 serial=Some(5) cancelled=false"),
    event(80, "lease serial=5 action=Released"),
    event(100, "request id=full-1 level=Full priority=Loupe"),
    event(115, "hit id=full-1 job=1 serial=Some(6)"),
    event(140, "lease serial=6 action=Released"),
    stage(2, 200, "Selected"), stage(2, 201, "ZoomInput"),
    event(205, "request id=loupe-2 level=Preview priority=Loupe"),
    event(210, "enqueue id=loupe-2 job=7 queued_us=209"),
    event(220, "start job=7 level=Preview"),
    event(250, "end job=7 cancelled=false"),
    event(300, "request id=full-2 level=Full priority=Loupe"),
    event(306, "enqueue id=full-2 job=8 queued_us=305"),
    event(310, "start job=8 level=Full"),
    event(350, "media_return job=8 serial=Some(10) decode_us=None"),
    event(355, "lease serial=10 action=Released"),
    event(510, "end job=8 serial=Some(11) cancelled=false first_decode_us=Some(410)"),
    event(515, "lease serial=11 action=Released"),
    stage(2, 1400, "FirstTileMerged"), stage(2, 1500, "FirstZoomTileLayer"),
    stage(2, 1600, "FocusProxy"), stage(2, 1800, "FullMerged"),
    "preview_trace dropped=0",
  ];
  const run = rows => gpuiZoomReport([[log, ...rows].join("\n")]).sessions[0].timeline;
  const [jpeg, raw, missing] = run(trace);
  assert.equal(jpeg.loupe.job, jpeg.full.job);
  assert.equal(jpeg.loupe.producer.queueUs, 15);
  assert.equal(jpeg.loupe.producer.startToDecodeUs, 5);
  assert.equal(jpeg.loupe.resource.requestToLastReleaseUs, 60);
  assert.equal(jpeg.full.admission, "hit");
  assert.equal(jpeg.full.resource.requestToLastReleaseUs, 40);
  assert.equal(raw.loupe.level, "Preview");
  assert.equal(raw.full.atMs, 0.1);
  assert.equal(raw.full.producer.startToDecodeUs, null);
  assert.equal(raw.full.producer.interimToDecodeUs, 60);
  assert.equal(raw.full.firstResource.requestToLastReleaseUs, 55);
  assert.equal(raw.full.resource.requestToLastReleaseUs, 215);
  assert.equal(raw.stagesMs.firstTile, 1.2);
  assert.equal(raw.stagesMs.firstZoomTileLayer, 1.3);
  assert.equal(jpeg.stagesMs.firstZoomTileLayer, undefined);
  assert.equal(run([...trace, stage(2, 1560, "FirstZoomTileLayer")])[1].stagesMs.firstZoomTileLayer, null);
  assert.equal(raw.stagesMs.focus, 1.4);
  assert.equal(raw.stagesMs.fullMerged, 1.6);
  assert.equal(missing.stagesMs, null);
  assert.equal(run(trace.slice(0, -1)), null);
  assert.equal(run([...trace, "preview_trace dropped=1"]), null);
  assert.equal(run([...trace, event(530, "lease serial=11 action=Refreshed")])[1].full.resource.requestToLastReleaseUs, null);
  assert.equal(run([...trace, stage(2, 1650, "FocusProxy")])[1].stagesMs.focus, null);
  assert.equal(run([...trace, event(400, "join_active id=full-2 job=8")])[1].full, null);
  assert.equal(run(trace.map(row => row.replace("job=8 level=Full", "job=8 level=Preview")))[1].full, null);
  assert.equal(run(trace.map(row => row.replace("job=8 level=Full", "job=8 job=1 level=Full")))[1].full, null);
  const cancelled = run(trace.map(row => row.replace("serial=Some(11) cancelled=false",
    "serial=Some(11) cancelled=true cancelled_us=Some(490)")));
  assert.equal(cancelled[1].full.producer.cancelToEndUs, 20);
});

test("orders neighbor requests against the current Full without inferring a decode from a hit", () => {
  const selected = stage(1, 100, "Selected");
  const merged = stage(1, 130, "FullMerged");
  const original = stage(1, 120, "OriginalAsFull");
  const request = "preview_trace us=150 event=request id=neighbor-1-0-4 level=Full priority=Preload epoch=Some(1)";
  const next = request.replace("us=150", "us=135").replace("-0-4", "-1-4");
  const hit = "preview_trace us=160 event=hit id=neighbor-1-0-4 job=19";
  const footer = "preview_trace dropped=0";
  const trace = [request, next, selected, original, hit, footer];
  const expected = { requests: 2, stage: "OriginalAsFull", firstRequestMs: 0.035, firstRequestMinusReadyUs: 15 };
  assert.deepEqual(gpuiNeighborOrder(trace), [{ selection: 1, ...expected }]);
  const first = gpuiZoomReport([[log, ...trace].join("\n")]).sessions[0].timeline[0];
  assert.deepEqual(first.neighborOrder, expected);
  assert.equal(first.stagesMs.fullMerged, null);
  assert.equal(first.neighborProducers, undefined);
  const gap = (...events) => gpuiNeighborOrder([selected, request, ...events, footer])[0].firstRequestMinusReadyUs;
  assert.equal(gap(merged), 20);
  assert.equal(gap(stage(1, 150, "FullMerged")), 0);
  assert.equal(gap(stage(1, 160, "FullMerged")), -10);
  for (const events of [[stage(1, 110, "BaseReady")], [merged, original], [merged, merged],
    [merged, request], [merged, selected], [stage(2, 140, "FullMerged")], [stage(1, 50, "OriginalAsFull")],
    [merged, next.replace("Some(1)", "Some(2)")], [merged, next.replace("us=135", "us=90")]]) {
    assert.equal(gap(...events), null);
  }
  assert.equal(gpuiNeighborOrder([request, "preview_trace dropped=1"]), null);
  assert.deepEqual(gpuiNeighborOrder([selected, merged, footer]), []);
});

test("separates a neighbor producer's cancellation from selection exit and both lease endpoints", () => {
  const event = (us, fields) => `preview_trace us=${us} event=${fields}`;
  const rows = [
    event(1, "lease_begin"), stage(1, 100, "Selected"),
    event(115, "request id=neighbor-1-0-4 level=Full priority=Preload"),
    event(140, "start job=19 level=Full"),
    event(145, "enqueue id=neighbor-1-0-4 job=19 queued_us=130"),
    event(150, "media_return job=19 serial=Some(5)"),
    event(160, "lease serial=5 action=Read(10)"),
    event(170, "lease serial=5 action=Released"),
    event(175, "lease serial=5 action=Unpinned(10)"),
    stage(2, 200, "Selected"), stage(1, 210, "SelectionEnded"),
    event(480, "end job=19 serial=Some(5) cancelled=true cancelled_us=Some(220)"),
  ];
  const report = (events, dropped = 0) => gpuiZoomReport([[log, ...events,
    `preview_trace dropped=${dropped}`].join("\n")]).sessions[0].timeline;
  const [owner, next] = report(rows);
  assert.equal(owner.stagesMs.selectionEnded, 0.11);
  assert.equal(next.neighborProducers, undefined);
  assert.deepEqual(owner.neighborProducers, [{
    job: 19, rank: 0, generation: 4, requestAtMs: 0.015, queuedAtMs: 0.03, startAtMs: 0.04, endAtMs: 0.38,
    cancelled: true, cancelledAtMs: 0.12, cancelToEndUs: 260,
    resource: { serial: "5", openPins: 0, lastReleaseAtMs: 0.07, lastUnpinAtMs: 0.075 },
  }]);
  const variant = (from, to) => report(rows.map(row => row.replace(from, to)))[0].neighborProducers;
  const withdrawn = report([...rows, event(230, "cancel_request id=neighbor-1-0-4 changed=true")]);
  assert.deepEqual(withdrawn[0].neighborProducers[0].withdrawal,
    { requestToWithdrawalUs: 115, changed: true });
  assert.equal(withdrawn[0].neighborProducers[0].cancelledAtMs, 0.12);
  assert.equal(variant("cancelled_us=Some(220)", "cancelled_us=Some(500)")[0].cancelledAtMs, null);
  assert.equal(variant(" cancelled_us=Some(220)", "")[0].cancelToEndUs, null);
  assert.equal(variant("lease_begin", "untracked")[0].resource, null);
  assert.equal(variant("neighbor-1-0-4", "neighbor-1-0"), undefined);
  assert.equal(variant("neighbor-1-0-4", "neighbor-1-0-9007199254740993"), undefined);
  assert.equal(variant("queued_us=130", "queued_us=141"), undefined);
  assert.equal(variant("enqueue id=", "join_active id="), undefined);
  assert.equal(report([...rows, rows[2]])[0].neighborProducers, undefined);
  assert.equal(report([...rows, event(117, "hit id=neighbor-1-0-4 job=19")])[0].neighborProducers, undefined);
  const partial = report(rows.slice(0, -1))[0].neighborProducers[0];
  assert.equal(partial.endAtMs, null);
  assert.equal(partial.cancelled, null);
  assert.equal(partial.resource, null);
  assert.equal(partial.firstResource.serial, "5");
  assert.equal(report(rows, 1), null);
});

test("separates a foreground RAW permit wait from a cancelled neighbor's worker tail", () => {
  const event = (us, fields) => `preview_trace us=${us} event=${fields}`;
  const rows = [
    stage(1, 10, "Selected"),
    event(15, "request id=neighbor-1-0-4 level=Full priority=Preload"),
    event(18, "enqueue id=neighbor-1-0-4 job=19 queued_us=17"),
    event(20, "start job=19 level=Full"),
    stage(2, 100, "Selected"),
    event(110, "request id=full-2 level=Full priority=Loupe"),
    event(117, "enqueue id=full-2 job=20 queued_us=115"),
    event(120, "start job=20 level=Full"),
    event(300, "end job=19 cancelled=true cancelled_us=Some(103) raw_permit_request_us=25 raw_permit_grant_us=26 raw_permit_return_us=199"),
    event(450, "end job=20 cancelled=false raw_permit_request_us=140 raw_permit_grant_us=200 raw_permit_return_us=400"),
    "preview_trace dropped=0",
  ];
  const timeline = entries => gpuiZoomReport([[log, ...entries].join("\n")]).sessions[0].timeline;
  const [previous, current] = timeline(rows);
  assert.deepEqual(previous.neighborProducers[0].rawPermit,
    { startToRequestUs: 5, waitUs: 1, grantToReturnUs: 173, returnToEndUs: 101 });
  assert.deepEqual(current.full.producer.rawPermit,
    { startToRequestUs: 20, waitUs: 60, grantToReturnUs: 200, returnToEndUs: 50 });
  for (const [from, to] of [["140", "119"], ["140", "201"], ["200", "401"], ["400", "451"],
    [" raw_permit_return_us=400", ""], ["140", "9007199254740993"]]) {
    const changed = rows.map(r => r.includes("end job=20 ") ? r.replace(from, to) : r);
    assert.equal(timeline(changed)[1].full.producer.rawPermit, undefined, from);
  }
});

test("tracks a shared neighbor resource through a later hit without repeating the producer", () => {
  const rows = [
    "preview_trace us=1 event=lease_begin",
    stage(1, 10, "Selected"),
    "preview_trace us=20 event=request id=neighbor-1-1-3 level=Full priority=Preload",
    "preview_trace us=35 event=enqueue id=neighbor-1-1-3 job=19 queued_us=30",
    "preview_trace us=40 event=start job=19 level=Full",
    "preview_trace us=50 event=media_return job=19 serial=Some(4)",
    "preview_trace us=55 event=lease serial=4 action=Released",
    "preview_trace us=60 event=end job=19 serial=Some(5) cancelled=false cancelled_us=None",
    "preview_trace us=65 event=lease serial=5 action=Released",
    stage(1, 70, "SelectionEnded"), stage(2, 80, "Selected"),
    "preview_trace us=90 event=request id=full-2 level=Full priority=Loupe",
    "preview_trace us=95 event=lease serial=5 action=Refreshed",
    "preview_trace us=100 event=hit id=full-2 job=19 serial=Some(5)",
    "preview_trace us=110 event=lease serial=5 action=Read(2)",
  ];
  const run = (...extra) => gpuiZoomReport([[log, ...rows, ...extra, "preview_trace dropped=0"].join("\n")])
    .sessions[0].timeline;
  const pending = run()[0].neighborProducers[0];
  assert.equal(pending.cancelled, false);
  assert.equal(pending.cancelledAtMs, null);
  assert.equal(pending.firstResource.lastReleaseAtMs, 0.045);
  assert.deepEqual(pending.resource, { serial: "5", openPins: 1, lastReleaseAtMs: null, lastUnpinAtMs: null });
  const [owner, next] = run("preview_trace us=120 event=lease serial=5 action=Released",
    "preview_trace us=140 event=lease serial=5 action=Unpinned(2)");
  assert.deepEqual(owner.neighborProducers[0].resource,
    { serial: "5", openPins: 0, lastReleaseAtMs: 0.11, lastUnpinAtMs: 0.13 });
  assert.equal(next.neighborProducers, undefined);
  assert.equal(next.full.job, 19);
  assert.equal(next.full.resource.requestToLastUnpinUs, 50);

  // The producer succeeded. Only its first consumer's file copy was
  // cancelled. The next selection reused the serial under a different pin.
  const cancelled = (...leave) => {
    const events = rows.filter(row => !row.includes("stage=SelectionEnded") && !row.includes("serial=4"))
      .map(row => row.replace("media_return job=19 serial=Some(4)", "media_return job=19 serial=Some(5) outcome=ok")
        .replace("end job=19", "end job=19 consumers=1 accepted=true"));
    return gpuiZoomReport([[log, ...events, ...leave,
      "preview_trace us=45 event=lease serial=5 action=Published(9)",
      "preview_trace us=46 event=lease serial=5 action=Unpinned(9)",
      "preview_trace us=64 event=lease serial=5 action=Read(1)",
      "preview_trace us=82 event=file_read serial=5 token=1 volume=None mapped=false bytes=120 elapsed_us=15 outcome=Cancelled copied_bytes=80",
      "preview_trace us=85 event=lease serial=5 action=Unpinned(1)",
      "preview_trace us=120 event=lease serial=5 action=Released",
      "preview_trace us=140 event=lease serial=5 action=Unpinned(2)",
      "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0].neighborProducers[0];
  };
  const left = stage(1, 70, "SelectionEnded");
  const producer = cancelled(left);
  assert.equal(producer.cancelled, false);
  assert.equal(producer.resource.lastUnpinAtMs, 0.13);
  assert.deepEqual(producer.resource.cancelledRead, {
    bytes: 120, copiedBytes: 80, readAtMs: 0.054, cancelledAtMs: 0.072, unpinnedAtMs: 0.075,
    cancelToUnpinUs: 3, leaveToUnpinUs: 15,
  });
  for (const leave of [[], [left, left], [stage(1, 63, "SelectionEnded")], [stage(1, 83, "SelectionEnded")]]) {
    assert.equal(cancelled(...leave).resource.cancelledRead.leaveToUnpinUs, null);
  }
});

test("a new neighbor reports the previous RAW producer only on a confirmed handoff", () => {
  const events = [
    stage(1, 30, "Selected"),
    "preview_trace us=100 event=request id=neighbor-1-1-1 level=Full priority=Preload",
    "preview_trace us=120 event=enqueue id=neighbor-1-1-1 job=19 queued_us=110",
    "preview_trace us=130 event=start job=19 level=Full",
    "preview_trace us=150 event=media_return job=19 serial=Some(5) decode_us=None",
    stage(2, 200, "Selected"),
    "preview_trace us=210 event=request id=neighbor-2-0-2 level=Full priority=Preload",
    "preview_trace us=220 event=enqueue id=neighbor-2-0-2 job=27 queued_us=215",
    "preview_trace us=230 event=start job=27 level=Full",
    "preview_trace us=250 event=media_return job=27 serial=Some(7) decode_us=None",
    "preview_trace us=480 event=end job=19 cancelled=true cancelled_us=Some(200) first_decode_us=Some(170)",
    "preview_trace us=510 event=end job=27 accepted=true serial=Some(8) cancelled=false first_decode_us=None reused_raw_job=19",
    "preview_trace dropped=0",
  ];
  const run = (from = "", to = "") => {
    const rows = events.map(row => row.replace(from, to));
    return gpuiZoomReport([[log, ...rows].join("\n")]).sessions[0].timeline[1].neighborProducers[0];
  };
  assert.equal(run().reusedRawJob, 19);
  for (const [from, to] of [
    [" reused_raw_job=19", ""], ["reused_raw_job=19", "reused_raw_job=27"],
    ["cancelled=true", "cancelled=false"], ["cancelled=false", "cancelled=true"],
    ["accepted=true", "accepted=false"], ["Some(8)", "None"], ["Some(8)", "Some(7)"],
    ["us=480 event=end job=19", "us=211 event=end job=19"],
    ["Some(170)", "Some(580)"], ["first_decode_us=None", "first_decode_us=Some(300)"],
    ["neighbor-1-1-1", "full-1"], ["job=19 level=Full", "job=19 level=Preview"],
    ["reused_raw_job=19", "reused_raw_job=19 reused_hsp_job=19"],
  ]) {
    assert.equal(run(from, to).reusedRawJob, undefined, from);
  }
});

test("attributes reused RAW development to the cancelled decoder without inventing another decode", () => {
  const events = [
    stage(2, 200, "Selected"),
    "preview_trace us=100 event=request id=neighbor-1-0-1 level=Full priority=Preload",
    "preview_trace us=120 event=enqueue id=neighbor-1-0-1 job=19 queued_us=110",
    "preview_trace us=130 event=start job=19 level=Full",
    "preview_trace us=150 event=media_return job=19 serial=Some(5) decode_us=None",
    "preview_trace us=210 event=request id=full-2 level=Full priority=Loupe",
    "preview_trace us=220 event=enqueue id=full-2 job=27 queued_us=215",
    "preview_trace us=230 event=start job=27 level=Full",
    "preview_trace us=250 event=media_return job=27 serial=Some(7) decode_us=None",
    "preview_trace us=480 event=end job=19 cancelled=true cancelled_us=Some(200) first_decode_us=Some(170)",
    "preview_trace us=510 event=end job=27 accepted=true serial=Some(8) cancelled=false first_decode_us=None reused_raw_job=19",
    "preview_trace dropped=0",
  ];
  const run = (from, to) => gpuiZoomReport([[log, ...events].join("\n").replace(from, to)])
    .sessions[0].timeline[1].full;
  const full = run("", "");
  assert.equal(full.job, 27);
  assert.equal(full.reusedRawJob, 19);
  assert.equal(full.producer.startToDecodeUs, null);
  assert.equal(full.producer.interimToDecodeUs, null);
  assert.equal(run(" reused_raw_job=19", "").reusedRawJob, undefined);
  for (const replacement of ["reused_raw_job=27", "reused_raw_job=-1", "reused_raw_job=123"]) {
    assert.equal(run("reused_raw_job=19", replacement).reusedRawJob, undefined);
  }
  assert.equal(run("accepted=true", "accepted=false").reusedRawJob, undefined);
  assert.equal(run("job=19 level=Full", "job=19 level=Preview").reusedRawJob, undefined);
  assert.equal(run("cancelled=true", "cancelled=false").reusedRawJob, undefined);
  assert.equal(run("enqueue id=full-2 job=27", "hit id=full-2 job=27 serial=Some(9)").reusedRawJob, undefined);
  assert.equal(run("reused_raw_job=19", "reused_raw_job=19 reused_hsp_job=19").reusedRawJob, undefined);
});

test("an HSP handoff uses only the cancelled Full producer's initial media decode", () => {
  const events = [
    stage(2, 200, "Selected"),
    "preview_trace us=100 event=request id=neighbor-1-0-1 level=Full priority=Preload",
    "preview_trace us=120 event=enqueue id=neighbor-1-0-1 job=19 queued_us=110",
    "preview_trace us=130 event=start job=19 level=Full",
    "preview_trace us=210 event=request id=full-2 level=Full priority=Loupe",
    "preview_trace us=220 event=enqueue id=full-2 job=27 queued_us=215",
    "preview_trace us=230 event=start job=27 level=Full",
    "preview_trace us=480 event=media_return job=27 outcome=ok decode_us=None serial=Some(8)",
    "preview_trace us=490 event=end job=27 accepted=true serial=Some(8) cancelled=false reused_hsp_job=19",
    "preview_trace us=500 event=media_return job=19 outcome=cancelled decode_us=Some(170)",
    "preview_trace us=510 event=end job=19 cancelled=true accepted=false cancelled_us=Some(200)",
    "preview_trace dropped=0",
  ];
  const run = (from, to) => gpuiZoomReport([[log, ...events].join("\n").replace(from, to)])
    .sessions[0].timeline[1].full;
  const full = run("", "");
  assert.equal(full.job, 27);
  assert.equal(full.reusedHspJob, 19);
  assert.equal(full.producer.startToDecodeUs, null);
  for (const [from, to] of [
    [" reused_hsp_job=19", ""], ["reused_hsp_job=19", "reused_hsp_job=19 reused_raw_job=19"],
    ["outcome=cancelled", "outcome=ok"], ["accepted=false", "accepted=true"],
    ["outcome=ok", "outcome=cancelled"], ["decode_us=None", "decode_us=Some(300)"],
    ["decode_us=None serial=Some(8)", "decode_us=None serial=Some(9)"],
    ["job=19 level=Full", "job=19 level=Preview"], ["cancelled=true", "cancelled=false"],
    ["cancelled=true", "cancelled=true first_decode_us=None"], ["accepted=true", "accepted=false"],
    [events[9], ""], ["decode_us=Some(170)", "decode_us=None"], ["Some(170)", "Some(129)"], ["Some(170)", "Some(501)"],
    ["us=510", "us=499"], ["enqueue id=full-2 job=27", "hit id=full-2 job=27 serial=Some(9)"],
  ]) {
    assert.equal(run(from, to).reusedHspJob, undefined, to);
  }
});

test("keeps GPUI HEIF timing within one process and rejects fallback IDs", () => {
  const win = JSON.parse(windowReport);
  const trace = [stage(1, 100, "Selected"),
    "preview_trace us=120 event=heif_request id=full-1 generation=private",
    "preview_trace us=180 event=session_enqueue id=full-1 queued_us=170",
    "preview_trace us=250 event=session_start id=full-1",
    "preview_trace us=300 event=heif_attempt id=full-1",
    "preview_trace us=600 event=session_end id=full-1 cancelled=true cancelled_us=Some(470)",
    "preview_trace dropped=0"];
  win.samples[0].trace = trace;
  win.samples[1].trace = [...trace, "preview_trace us=320 event=request id=full-1 level=Full priority=Loupe"];
  const [first, next] = gpuiZoomReport([JSON.stringify(win)]).sessions;
  assert.equal(first.timeline[0].heif.queueMs, 0.08);
  assert.equal(first.first.fullRequest, "heif");
  assert.equal(next.first.fullRequest, "unknown");
  assert.equal(first.timeline[0].heif.workerMs, 0.35);
  assert.equal(first.timeline[0].heif.requestToCancelMs, 0.35);
  assert.equal(first.timeline[0].full, null);
  assert.equal(next.timeline[0].heif, null);
  assert.equal(next.timeline[0].full, null);
  assert.ok(!JSON.stringify(first).includes("private"));
});

test("splits HEIF completion at the queue summary even when the store notice or worker trails the merge", () => {
  const summary = "preview_trace us=540 event=loupe_tile_queue id=full-1 slots=24 sent=3 peak_bytes=4800 tiles_at_peak=2 last_bytes=800 last_tiles=1";
  const merged = stage(1, 600, "FullMerged");
  const events = [stage(1, 100, "Selected"),
    "preview_trace us=120 event=heif_request id=full-1 generation=8",
    "preview_trace us=210 event=session_start id=full-1",
    "preview_trace us=250 event=heif_store id=full-1 session=heif-7 generation=8 access=Take",
    "preview_trace us=400 event=heif_complete id=full-1", summary, merged,
    stage(1, 610, "FullWorkerEnded"), stage(1, 620, "SelectionEnded"),
    "preview_trace us=630 event=session_end id=full-1 cancelled=true cancelled_us=Some(622)",
    "preview_trace us=510 event=heif_store_released session=heif-7 generation=8 reason=taken discarded=0"];
  const read = rows => gpuiZoomReport([[log, ...rows.toReversed(), "preview_trace dropped=0"].join("\n")])
    .sessions[0].timeline[0].heif;
  const session = read(events);
  assert.equal(session.completeToFullMergeMs, 0.2);
  assert.equal(session.cancelled, true);
  assert.deepEqual(session.tileHandoff, {
    completeToStoreNoticeUs: 110, queueSummaryMinusStoreNoticeUs: 30, queueSummaryToMergeUs: 60,
  });
  for (const notice of [400, 540, 581, 645]) {
    const timing = read(events.with(-1, events.at(-1).replace("510", String(notice))));
    assert.equal(timing.tileHandoff.queueSummaryMinusStoreNoticeUs, 540 - notice);
    assert.equal(Object.values(timing.tileHandoff).reduce((a, b) => a + b), timing.completeToFullMergeMs * 1000);
  }
  for (const replacement of ["", summary.replace("540", "399"), summary.replace("540", "601"),
    summary.replace("4800", "4801"), summary.replace("full-1", "full-2")]) {
    const partial = read(events.with(5, replacement));
    assert.equal(partial.tileHandoff, undefined);
    assert.equal(partial.completeToFullMergeMs, 0.2);
  }
  for (const extra of [summary, merged, events.at(-1), stage(1, 550, "SelectionEnded")]) {
    assert.equal(read([...events, extra]).tileHandoff, undefined);
  }
  assert.equal(read(events.with(6, "")).tileHandoff, undefined);
  const abandoned = read(events.with(-1, events.at(-1).replace("taken", "cancelled")));
  assert.equal(abandoned.tileHandoff, undefined);
  assert.equal(abandoned.tileStore.reason, "cancelled");
});

const stripMarker = "delivery=tiff_strip id=full-1";
const stripTrace = [
  stage(1, 100, "Selected"),
  "preview_trace us=120 event=request id=full-1 level=Full priority=Loupe epoch=Some(3)",
  // The worker can start before the enqueue row is printed.
  "preview_trace us=250 event=session_start id=full-1 slots=2",
  "preview_trace us=270 event=session_enqueue id=full-1 queued_us=170",
  stage(1, 300, "FirstTileSent"), stage(1, 320, "FirstTileMerged"),
  stage(1, 350, "CenteredFocusSent"), stage(1, 350, "CenteredViewportSent"),
  stage(1, 550, "FullTilesSent"), stage(1, 570, "FullWorkerEnded"),
  "preview_trace us=600 event=session_end id=full-1 cancelled=false tail_us=None cancelled_us=None",
  stage(1, 630, "FullMerged"), stage(1, 650, "SelectionEnded"), "preview_trace dropped=0",
];

test("joins direct TIFF sends to a single Full session in window reports and raw logs", () => {
  const win = JSON.parse(windowReport);
  for (const sample of win.samples) sample.trace = stripTrace;
  win.samples[0].measurements.push({ delivery: "tiff_strip", id: "full-1" });
  const [first, next] = gpuiZoomReport([JSON.stringify(win)]).sessions;
  const [entry] = first.timeline;
  assert.deepEqual(entry.tiffStrip, {
    atMs: 0.02, queuedAtMs: 0.07, startAtMs: 0.15, endAtMs: 0.5,
    admissionMs: 0.05, queueMs: 0.08, workerMs: 0.35,
    cancelled: false, requestToCancelMs: null, cancelToEndMs: null, tailUs: null,
    firstTileSentAtMs: 0.2, firstTileHandoffMs: 0.02,
    centered: { focusSentAtMs: 0.25, viewportSentAtMs: 0.25 },
    allTilesSentAtMs: 0.45, finalHandoffMs: 0.08,
  });
  assert.equal(entry.artifact, undefined);
  assert.equal(entry.heif, null);
  assert.equal(entry.full, null);
  assert.equal(next.timeline[0].tiffStrip, undefined);
  assert.equal(first.first.fullRequest, "tiff_strip");
  assert.equal(next.first.fullRequest, "unknown");
  const raw = [stripMarker, log, ...stripTrace].join("\n");
  assert.deepEqual(gpuiZoomReport([raw]).sessions[0].timeline[0].tiffStrip, entry.tiffStrip);
  const early = raw.replace(/^.*stage=Centered.*$/gm, "");
  const strip = gpuiZoomReport([early]).sessions[0].timeline[0].tiffStrip;
  assert.equal(strip.centered, undefined);
  assert.equal(strip.allTilesSentAtMs, 0.45);
});

test("keeps cancelled TIFF work and its measured tail separate from completed tile delivery", () => {
  const raw = [log, stripMarker, ...stripTrace.slice(0, 6), stage(1, 355, "SelectionEnded"),
    stage(1, 570, "FullWorkerEnded"),
    "preview_trace us=600 event=session_end id=full-1 cancelled=true tail_us=Some(238) cancelled_us=Some(360)",
    "preview_trace dropped=0"].join("\n");
  const read = text => gpuiZoomReport([text]).sessions[0].timeline[0].tiffStrip;
  const strip = read(raw);
  assert.equal(strip.cancelled, true);
  assert.equal(strip.requestToCancelMs, 0.24);
  assert.equal(strip.cancelToEndMs, 0.24);
  assert.equal(strip.tailUs, 238);
  assert.equal(strip.firstTileSentAtMs, 0.2);
  assert.equal(strip.centered, undefined);
  assert.equal(strip.allTilesSentAtMs, null);
  assert.equal(read(raw.replace(stripTrace[4], "")), undefined);
  assert.equal(read(raw.replace(stripTrace[4], "").replace(stripTrace[5], "")).firstTileSentAtMs, null);
  assert.deepEqual(read(raw + "\n" + stripTrace[6]).centered, { focusSentAtMs: 0.25, viewportSentAtMs: null });
  for (const change of ["Some(999)", "None", "Some(-1)"]) {
    assert.equal(read(raw.replace("Some(360)", change)), undefined);
    assert.equal(read(raw.replace("Some(238)", change)), undefined);
  }
});

test("rejects ambiguous, incomplete or out-of-order TIFF sessions without inferring them from HEIF or artifacts", () => {
  const raw = [log, stripMarker, ...stripTrace].join("\n");
  const absent = text => {
    const session = gpuiZoomReport([text]).sessions[0];
    assert.equal(session.timeline?.[0]?.tiffStrip, undefined);
    assert.equal(session.first.fullRequest, "unknown");
  };
  for (const extra of [stripMarker, "delivery=tiff_artifact id=full-1", ...stripTrace.slice(0, 5),
    stripTrace[6], stripTrace[10], stage(1, 270, "FullPixelsReady"),
    "preview_trace us=150 event=heif_request id=full-1 purpose=Selected",
    "preview_trace us=150 event=hit id=full-1 job=9", "preview_trace dropped=1"]) absent(raw + "\n" + extra);
  for (const row of [stripMarker, ...stripTrace.slice(0, 5), stripTrace[6], stripTrace[7],
    stripTrace[8], stripTrace[10], stripTrace.at(-1)]) absent(raw.replace(row, ""));
  for (const [from, to] of [
    [stripMarker, "delivery=tiff_strip id=full-2"], ["event=request", "event=heif_request"],
    ["level=Full", "level=Preview"], ["priority=Loupe", "priority=Preload"],
    ["queued_us=170", "queued_us=251"], ["queued_us=170", "queued_us=119"],
    ["queued_us=170", "queued_us=170 queued_us=171"], ["us=300 ", "us=300 us=301 "],
    ["us=300 ", "us=240 "], ["us=350 ", "us=351 "], ["us=550 ", "us=610 "],
    ["us=600 ", "us=9007199254740992 "], ["session_start id=full-1", "session_start id=full-2"],
    ["tail_us=None", "tail_us=Some(10)"], ["dropped=0", "dropped=1"],
  ]) absent(raw.replace(from, to));
});

function regionStage(revision, us, name, selection = 1) {
  return `preview_trace us=${us} event=loupe_region id=full-${selection} revision=${revision} stage=${name}`;
}

const firstPage = [
  regionStage(2, 1200, "Requested"), regionStage(2, 1300, "Started"),
  regionStage(2, 4300, "Decoded"), regionStage(2, 4800, "Prepared"), regionStage(2, 5000, "Merged"),
];

function viewStage(view, us, stage, region = "none", selection = 1) {
  return `preview_trace us=${us} event=loupe_view id=full-${selection} view=${view} stage=${stage} region=${region}`;
}

test("keeps queued and running region cancellations with their original selection and revision", () => {
  const trace = [
    stage(1, 100, "Selected"), viewStage(1, 200, "Input"),
    regionStage(1, 300, "Requested"), regionStage(1, 1100, "Cancelled"), ...firstPage,
    viewStage(1, 5100, "TargetLayer"), viewStage(1, 5200, "Covered", 2), stage(1, 5300, "SelectionEnded"),
    stage(2, 5400, "Selected"), regionStage(1, 5500, "Requested", 2), regionStage(1, 5600, "Started", 2),
    regionStage(1, 5700, "Decoded", 2), regionStage(1, 5750, "Prepared", 2), regionStage(2, 5800, "Requested", 2),
    regionStage(2, 5900, "Cancelled", 2), stage(2, 6000, "SelectionEnded"), regionStage(1, 6100, "Cancelled", 2),
  ];
  const run = dropped => gpuiZoomReport([[log, ...trace.toReversed(), `preview_trace dropped=${dropped}`].join("\n")])
    .sessions[0].timeline;
  const [first, second, unobserved] = run(0);
  assert.deepEqual(first.cancelledRegions, [
    { revision: 1, requestedAtMs: 0.2, startedAtMs: null, cancelledAtMs: 1 },
  ]);
  assert.equal(first.views[0].region.revision, 2);
  assert.equal(first.views[0].region.regionDecodeMs, 3);
  assert.equal(first.views[0].targetLayerAtMs, 5);
  assert.deepEqual(second.cancelledRegions, [
    { revision: 1, requestedAtMs: 0.1, startedAtMs: 0.2, decodedAtMs: 0.3, preparedAtMs: 0.35, cancelledAtMs: 0.7 },
    { revision: 2, requestedAtMs: 0.4, startedAtMs: null, cancelledAtMs: 0.5 },
  ]);
  assert.ok(!("cancelledRegions" in unobserved));
  assert.equal(run(1), null);
});

test("never infers a cancelled page from a missing merge or a conflicting region history", () => {
  const requested = regionStage(1, 200, "Requested"), cancelled = regionStage(1, 500, "Cancelled");
  const started = regionStage(1, 250, "Started");
  const read = (...events) => gpuiZoomReport([[log, stage(1, 100, "Selected"), ...events,
    "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0];
  for (const extra of [requested, cancelled, regionStage(1, 510, "Started"), regionStage(1, 300, "Decoded"),
    regionStage(1, 450, "Merged"), regionStage(1, 490, "Failed"), stage(1, 150, "SelectionEnded")]) {
    assert.ok(!("cancelledRegions" in read(requested, cancelled, extra)));
  }
  for (const events of [[requested], [cancelled], [requested, regionStage(1, 500, "Cancelled", 2)],
    [requested, started, started, cancelled], [requested, regionStage(1, 2 ** 53, "Cancelled")]]) {
    assert.ok(!("cancelledRegions" in read(...events)));
  }
});

test("pairs viewport inputs with exact page revisions and keeps Fit separate from rezoom", () => {
  const win = JSON.parse(panWindow(stepRows, "pan-step"));
  win.samples[0].trace = [
    stage(1, 100, "Selected"), stage(1, 1000, "ZoomInput"), stage(1, 5100, "FocusProxy"),
    viewStage(1, 1000, "Input"), ...firstPage, regionStage(7, 4500, "Merged"),
    viewStage(1, 5200, "Covered", 2), viewStage(2, 5300, "Input"),
    ...firstPage.map(line => line.replace("revision=2", "revision=8").replace("us=", "us=1")),
    viewStage(2, 15200, "Covered", 8), viewStage(3, 15300, "Input"), viewStage(3, 15400, "Covered", 2),
    viewStage(4, 15500, "Input"), viewStage(4, 16500, "Covered"),
    viewStage(5, 16500, "Input"), viewStage(5, 17600, "Covered"),
    stage(1, 17800, "SelectionEnded"),
  ].toReversed().concat("preview_trace dropped=0");
  const { timeline, first } = gpuiZoomReport([JSON.stringify(win)], "pan-step").sessions[0];
  const { views } = timeline[0];
  assert.deepEqual(views.map(row => [row.view, row.action, row.elapsedMs]), [
    [1, "actual", 4.2], [2, "panOut", 9.9], [3, "panBack", 0.1], [4, "fit", 1], [5, "rezoom", 1.1],
  ]);
  assert.equal(first.regionDecodeMs, 3);
  assert.equal(views[1].inputAtMs, 5.2);
  assert.equal(views[1].coveredAtMs, 15.1);
  assert.deepEqual(views[1].region, { revision: 8, requestedAtMs: 11.1, mergedAtMs: 14.9,
    regionQueueMs: 0.1, regionDecodeMs: 3, regionTileMs: 0.5, regionMergeMs: 0.2 });
  assert.deepEqual(views[2].region, { revision: 2, requestedAtMs: 1.1, mergedAtMs: 4.9 });
  assert.equal(views[3].region, null);
  assert.equal(views[4].region, null);
  assert.ok(views.every(row => !("targetLayerAtMs" in row)));
  win.samples[0].trace.unshift(...[5050, 15100, 15390, 16400, 17000].map((us, i) =>
    viewStage(i + 1, us, "TargetLayer")));
  const observed = gpuiZoomReport([JSON.stringify(win)], "pan-step").sessions[0].timeline[0].views;
  assert.deepEqual(observed.map(row => row.targetLayerAtMs), [4.95, 15, 15.29, 16.3, 16.9]);
  assert.ok(observed.every(row => row.layerOrder === "ordered"));
  assert.deepEqual(observed.map(({ targetLayerAtMs, layerOrder, ...row }) => row), views);
});

test("retains old GPUI callbacks before or without a target layer and audits every new step", () => {
  const old = JSON.parse(panWindow(stepRows, "pan-step"));
  const trace = [stage(1, 100, "Selected")];
  for (let view = 1; view <= 5; view++) {
    const start = view * 1000;
    trace.push(viewStage(view, start, "Input"), viewStage(view, start + 200, "Covered"));
    if (view !== 2) trace.push(viewStage(view, start + (view === 1 ? 300 : 100), "TargetLayer"));
  }
  trace.push(viewStage(3, 3150, "TargetLayer"), "preview_trace dropped=0");
  old.samples[0].trace = trace;
  const read = capture => gpuiZoomReport([JSON.stringify(capture)], "pan-step");
  const result = read(old);
  assert.equal(result.proxy, "state");
  const { views } = result.sessions[0].timeline[0];
  assert.deepEqual(views.map(row => row.layerOrder), ["earlyCallback", "missing", "invalid", "ordered", "ordered"]);
  assert.deepEqual(views.map(row => row.elapsedMs), Array(5).fill(0.2));
  assert.equal(views[0].targetLayerAtMs, null);
  assert.equal(result.sessions[0].first.viewport, 25);

  const current = structuredClone(old);
  const sample = current.samples[0];
  sample.measurements[0].proxy = "layer";
  const comparePan = other => gpuiZoomReport([current, other].map(row => JSON.stringify(row)), "pan-step", { compare: true });
  const noTrace = structuredClone(current);
  delete noTrace.samples[0].trace;
  assert.equal(read(noTrace).proxy, "layer");
  assert.throws(() => comparePan(noTrace), /target layer/);
  sample.trace = trace.filter(line => !line.includes("stage=TargetLayer"));
  assert.ok(read(current).sessions[0].timeline[0].views.every(row => row.layerOrder === "missing"));
  sample.trace.unshift(...[1, 2, 3, 4, 5].map(view => viewStage(view, view * 1000 + 150, "TargetLayer")));
  assert.equal(comparePan(noTrace).proxy, "layer");
  assert.throws(() => comparePan(old), /state and layer/);
});

test("separates layer and state proxies without requiring a trace", () => {
  const measured = log.replaceAll("input_ms=", "proxy=layer input_ms=");
  assert.equal(gpuiZoomReport([measured]).proxy, "layer");
  assert.equal(gpuiZoomReport([rapidLog.replace("input_ms=", "proxy=layer input_ms=")], "rapid").proxy, "layer");
  assert.throws(() => gpuiZoomReport([log, measured]), /state and layer/);
  assert.throws(() => gpuiZoomReport([measured.replace("proxy=layer ", "")]), /every GPUI zoom input/);
  assert.throws(() => gpuiZoomReport([measured.replace("proxy=layer", "proxy=unknown")]), /every GPUI zoom input/);
  assert.throws(() => gpuiZoomReport([measured.replace("leave_ms=", "proxy=layer leave_ms=")]), /every GPUI zoom input/);
});

test("binds the target layer to one viewport and selection, independently of the first visible tile", () => {
  const selected = stage(1, 100, "Selected"), input = viewStage(1, 200, "Input");
  const target = viewStage(1, 500, "TargetLayer"), covered = viewStage(1, 600, "Covered");
  const read = (...rows) => gpuiZoomReport([[log, selected, input, stage(1, 300, "FirstZoomTileLayer"),
    ...rows, "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0];
  const observed = read(covered, target);
  assert.equal(observed.stagesMs.firstZoomTileLayer, 0.2);
  assert.equal(observed.views[0].targetLayerAtMs, 0.4);
  assert.equal(observed.views[0].coveredAtMs, 0.5);
  for (const invalid of [[target, target], [viewStage(1, 199, "TargetLayer")], [viewStage(1, 601, "TargetLayer")],
    [viewStage(1, 500, "TargetLayer", 1)], [viewStage(1, "NaN", "TargetLayer")]]) {
    const { views } = read(covered, ...invalid);
    assert.equal(views[0].targetLayerAtMs, null);
    assert.equal(views[0].coveredAtMs, 0.5);
  }
  assert.equal(read(target).views[0].targetLayerAtMs, null);
  assert.equal(read(covered, target, viewStage(2, 550, "Input")).views[0].targetLayerAtMs, null);
  const trace = [rapidLog, selected, target, stage(3, 100, "Selected"), ...[input, covered].map(line =>
    line.replace("full-1", "full-3")), "preview_trace dropped=0"];
  const { timeline } = gpuiZoomReport([trace.join("\n")], "rapid").sessions[0];
  assert.ok(!("targetLayerAtMs" in timeline[2].views[0]));
});

test("separates the Actual focus merge and each focus layer from viewport coverage", () => {
  const win = JSON.parse(panWindow(stepRows, "pan-step"));
  const trace = [stage(1, 100, "Selected"), stage(1, 1250, "FocusProxy")];
  for (const view of [1, 2, 3, 4, 5]) {
    const us = view * 1000;
    trace.push(viewStage(view, us, "Input"), viewStage(view, us + 400, "TargetLayer"), viewStage(view, us + 500, "Covered"));
  }
  const read = (...extra) => {
    win.samples[0].trace = [...trace, ...extra].toReversed().concat("preview_trace dropped=0");
    return gpuiZoomReport([JSON.stringify(win)], "pan-step").sessions[0].timeline[0].views;
  };
  const layers = [1, 2, 3, 5].map(view => viewStage(view, view * 1000 + 200, "FocusLayer"));
  const old = read();
  assert.ok(old.every(view => !("focusMergedAtMs" in view) && !("focusLayerAtMs" in view)));
  const observed = read(...layers, viewStage(1, 1100, "FocusMerged"));
  assert.deepEqual(observed.map(view => view.focusLayerAtMs), [1.1, 2.1, 3.1, undefined, 5.1]);
  assert.deepEqual(observed[0], { ...old[0], focusMergedAtMs: 1, focusLayerAtMs: 1.1 });
  assert.ok(observed.slice(1).every(view => !("focusMergedAtMs" in view)));
  const invalid = read(...layers, viewStage(4, 4100, "FocusLayer"), viewStage(2, 2100, "FocusMerged"));
  assert.deepEqual(invalid[3], { ...old[3], focusLayerAtMs: null });
  assert.deepEqual(invalid[1], { ...old[1], focusLayerAtMs: 2.1, focusMergedAtMs: null });
  Object.assign(win.samples[0].measurements[0], { focus_ready: "true", viewport_ready: "false" });
  assert.deepEqual(read(...layers, viewStage(1, 1100, "FocusMerged"))[0],
    { ...old[0], focusLayerAtMs: 1.1, focusMergedAtMs: null });
});

test("isolates invalid focus events without changing the target layer or callback", () => {
  const target = viewStage(1, 500, "TargetLayer"), covered = viewStage(1, 600, "Covered");
  const layer = viewStage(1, 400, "FocusLayer"), merged = viewStage(1, 300, "FocusMerged");
  const read = (...events) => gpuiZoomReport([[log, stage(1, 100, "Selected"), viewStage(1, 200, "Input"),
    ...events, "preview_trace dropped=0"].join("\n")]).sessions[0].timeline[0].views[0];
  const intact = read(target, covered);
  for (const bad of [[layer, layer], [viewStage(1, 199, "FocusLayer")], [viewStage(1, 501, "FocusLayer")],
    [viewStage(1, "NaN", "FocusLayer")], [viewStage(1, 400, "FocusLayer", 1)], [layer, stage(1, 399, "FocusProxy")]]) {
    assert.deepEqual(read(target, covered, ...bad), { ...intact, focusLayerAtMs: null });
  }
  for (const bad of [[merged, merged], [viewStage(1, 199, "FocusMerged")], [viewStage(1, 401, "FocusMerged")],
    [viewStage(1, 300, "FocusMerged", 1)], [viewStage(1, 2 ** 53, "FocusMerged")]]) {
    assert.deepEqual(read(target, covered, layer, ...bad), { ...intact, focusLayerAtMs: 0.3, focusMergedAtMs: null });
  }
  const overlap = read(target, covered, layer, merged, viewStage(2, 550, "Input"));
  assert.equal(overlap.focusLayerAtMs, null);
  assert.equal(overlap.focusMergedAtMs, null);
  assert.equal(read(target, covered, merged).focusMergedAtMs, null);
  assert.equal(read(target, covered, layer, merged, stage(1, 250, "OriginalAsFull")).focusMergedAtMs, null);
  assert.equal(read(target, viewStage(1, 600, "Covered", 1), layer, merged).focusMergedAtMs, null);
  assert.deepEqual(read(target, covered, viewStage(1, 500, "FocusLayer"), viewStage(1, 500, "FocusMerged"),
    stage(1, 500, "FocusProxy")), { ...intact, focusLayerAtMs: 0.4, focusMergedAtMs: 0.4 });
});

test("never borrows viewport coverage or page timings from an ambiguous or unrelated event", () => {
  const input = viewStage(1, 1000, "Input"), covered = viewStage(1, 5200, "Covered", 2);
  const run = (...events) => gpuiZoomReport([[log, stage(1, 100, "Selected"), stage(1, 1000, "ZoomInput"),
    stage(1, 5100, "FocusProxy"), ...firstPage, ...events, "preview_trace dropped=0"].join("\n")]).sessions[0];
  assert.equal(run().timeline[0].views, undefined);
  assert.equal(run().first.regionDecodeMs, 3);
  for (const extra of [[], [covered, covered], [viewStage(1, 990, "Covered", 2)], [viewStage(1, 5100, "Covered", 2, 2)],
    [viewStage(1, 5200, "Covered", 2 ** 53)], [covered + " region=3"], [covered, stage(1, 5150, "SelectionEnded")]]) {
    const { timeline, first } = run(input, ...extra);
    assert.deepEqual(timeline[0].views, [{ view: 1, action: "actual", inputAtMs: 0.9,
      coveredAtMs: null, elapsedMs: null, region: null }]);
    assert.equal(first.regionDecodeMs, null);
  }
  for (const extra of [[viewStage(1, 5200, "Covered")], [viewStage(1, 5200, "Covered", 3)],
    [covered, firstPage[2]], [covered, regionStage(2, 4900, "Cancelled")], [viewStage(1, 4900, "Covered", 2)]]) {
    const { first, timeline } = run(input, ...extra);
    assert.equal(first.regionDecodeMs, null);
    assert.equal(timeline[0].views[0].region, null);
  }
  assert.equal(run(input, input, covered).first.regionDecodeMs, null);
  const overlap = run(input, covered, viewStage(2, 5100, "Input"), viewStage(2, 5300, "Covered"));
  assert.deepEqual(overlap.timeline[0].views.map(v => v.elapsedMs), [null, null]);
});

const fitJpeg = [
  stage(1, 600, "BaseJpegDecodeStarted"), stage(1, 4600, "BaseJpegDecoded"),
  stage(1, 6850, "BaseJpegResized"), stage(1, 7500, "BaseJpegOriented"),
  stage(1, 7650, "BaseJpegColorReady"),
];

test("times JPEG Fit processing per selection, leaving unobserved handoffs unknown", () => {
  const capture = JSON.parse(windowReport);
  capture.samples[0].trace = [
    stage(1, 100, "Selected"), stage(1, 300, "BaseBytesReady"), ...fitJpeg.toReversed(),
    stage(1, 8150, "BaseReady"), stage(1, 8300, "SelectionEnded"),
    stage(2, 8400, "Selected"), ...fitJpeg.map(line => line.replace("full-1", "full-2").replace(/us=\d+/, "us=8500")),
    stage(3, 9000, "Selected"), stage(3, 9100, "BaseReady"), "preview_trace dropped=0",
  ];
  const [first, next, legacy] = gpuiZoomReport([JSON.stringify(capture)]).sessions[0].timeline;
  assert.deepEqual(first.jpegFit, { bytesToDecodeMs: 0.3, decodeMs: 4, resizeMs: 2.25,
    orientationRgbaMs: 0.65, colorMs: 0.15, colorToBaseMs: 0.5 });
  assert.deepEqual(next.jpegFit, { bytesToDecodeMs: null, decodeMs: 0, resizeMs: 0,
    orientationRgbaMs: 0, colorMs: 0, colorToBaseMs: null });
  assert.ok(!("jpegFit" in legacy));
});

test("omits ambiguous, incomplete or contradictory JPEG Fit timings without losing zoom results", () => {
  const start = stage(1, 100, "Selected");
  const partial = fitJpeg.slice(0, -1);
  for (const rows of [
    partial, [...partial, stage(2, 7650, "BaseJpegColorReady")],
    [...fitJpeg, fitJpeg[2]], [...fitJpeg, start], [...fitJpeg, stage(1, 7651, "SelectionEnded"), stage(1, 7700, "BaseReady")],
    [...fitJpeg, stage(1, 601, "BaseBytesReady")], [...fitJpeg, stage(1, 7649, "BaseReady")],
    [...fitJpeg, stage(1, 300, "BaseBytesReady"), stage(1, 301, "BaseBytesReady")],
    [...partial, stage(1, 7499, "BaseJpegColorReady")], [...partial, stage(1, 2 ** 53, "BaseJpegColorReady")],
    [...partial, stage(1, "bad", "BaseJpegColorReady")], [...partial, fitJpeg.at(-1) + " us=8000"],
    [stage(1, 99, "BaseJpegDecodeStarted"), ...fitJpeg.slice(1)],
  ]) {
    const report = gpuiZoomReport([[log, start, ...rows, "preview_trace dropped=0"].join("\n")]);
    assert.equal(report.sessions[0].timeline?.[0].jpegFit, undefined);
    assert.equal(report.total.viewport.count, 4);
  }
  const lost = gpuiZoomReport([[log, start, ...fitJpeg, "preview_trace dropped=1"].join("\n")]);
  assert.equal(lost.sessions[0].timeline, null);
});

test("times the first accepted JPEG window without including a replaced job or later pan", () => {
  const trace = [
    stage(1, 100, "BaseReadStarted"), stage(1, 800, "BaseBytesReady"),
    stage(1, 900, "PageSourceReady"), stage(1, 950, "PageSourceMerged"),
    stage(1, 1000, "ZoomInput"), regionStage(1, 1050, "Requested"),
    ...firstPage.toReversed(), regionStage(1, 4600, "Cancelled"), stage(1, 7100, "FocusProxy"),
    ...firstPage.map(line => line.replace("revision=2", "revision=3").replace("us=", "us=1")),
    "preview_trace dropped=0",
  ];
  const report = gpuiZoomReport([[log, ...trace].join("\n")]);
  const { first, last } = report.sessions[0];
  assert.equal(first.baseReadMs, 0.7);
  assert.equal(first.baseBytesToPageSourceMs, 0.1);
  assert.equal(first.pageSourceHandoffMs, 0.05);
  assert.equal(first.inputToRegionRequestMs, 0.2);
  assert.equal(first.regionQueueMs, 0.1);
  assert.equal(first.regionDecodeMs, 3);
  assert.equal(first.regionTileMs, 0.5);
  assert.equal(first.regionMergeMs, 0.2);
  assert.equal(first.regionToFocusMs, 2.1);
  assert.equal(last.regionDecodeMs, null);
  assert.equal(report.total.regionDecodeMs.count, 1);
  assert.equal(report.byDelay[0].regionMergeMs.max, 0.2);
  assert.equal(gpuiZoomReport([[log, ...trace.slice(0, -1), "preview_trace dropped=1"].join("\n")])
    .total.regionDecodeMs, null);
});

test("leaves incomplete or ambiguous JPEG revisions out of the breakdown only", () => {
  const partial = firstPage.slice(0, -1);
  for (const rows of [
    partial, [...partial, regionStage(3, 5000, "Merged")], [...partial, regionStage(2, 5000, "Merged", 2)],
    [...partial, regionStage(2, 4600, "Merged")], [...partial, regionStage(2, 8000, "Merged")],
    [...partial, regionStage(2, 2 ** 53, "Merged")], [...firstPage, regionStage(2, 1400, "Started")],
    [...firstPage, regionStage(2, 5200, "Failed")], [...firstPage, regionStage(2, 5200, "Cancelled")],
    [...firstPage, regionStage(3, 5200, "Merged")], [...firstPage, stage(1, 1200, "ZoomInput")],
    firstPage.map(line => line.replace("revision=2", "revision=0")),
    firstPage.map(line => line.replace("us=1200", "us=900")),
  ]) {
    const trace = [stage(1, 1000, "ZoomInput"), ...rows, stage(1, 7100, "FocusProxy"),
      stage(1, 400, "BaseReadStarted"), stage(1, 800, "BaseBytesReady"),
      stage(1, 900, "PageSourceReady"), stage(1, 910, "PageSourceReady"), "preview_trace dropped=0"];
    const report = gpuiZoomReport([[log, ...trace].join("\n")]);
    assert.equal(report.total.regionDecodeMs, null);
    assert.equal(report.total.regionToFocusMs, null);
    assert.equal(report.total.baseReadMs.max, 0.4);
    assert.equal(report.total.baseBytesToPageSourceMs, null);
    assert.equal(report.total.response.count, 4);
  }
});

test("separates first submitted layer, base readiness and trace response from probe timings", () => {
  const trace = ["Photo", "Thumbnail", "Interim", "Full"].flatMap((type, i) => [
    stage(i + 1, 100, "Selected"), stage(i + 1, 100 + i * 1250, `First${type}Layer`),
    stage(i + 1, 4210, "BaseReady"), stage(i + 1, 150, "ZoomInput"), stage(i + 1, 321, "ResponseProxy"),
  ]);
  const report = gpuiZoomReport([[log, ...trace, "preview_trace dropped=0"].join("\n")]);
  assert.deepEqual(report.total.selectedToFirstLayerMs, { count: 4, p50: 1.25, p95: 3.75, max: 3.75 });
  assert.equal(report.sessions[0].first.firstLayer, "photo");
  assert.equal(report.sessions[0].first.selectedToFirstLayerMs, 0);
  assert.equal(report.byFirstLayer.thumbnail.selectedToFirstLayerMs.max, 1.25);
  assert.equal(report.byFirstLayer.interim.selectedToFirstLayerMs.max, 2.5);
  assert.equal(report.byFirstLayer.full.selectedToFirstLayerMs.max, 3.75);
  assert.equal(report.byDelay[0].selectedToBaseReadyMs.max, 4.11);
  assert.equal(report.byDelay[0].selectedToInputMs.max, 0.05);
  assert.equal(report.total.zoomInputToResponseProxyMs.p50, 0.171);
  assert.equal(report.total.response.p50, 10);
});

test("invalidates only ambiguous, missing or invalid endpoint pairs within a selection", () => {
  const trace = [
    stage(1, 20, "Selected"), stage(1, 40, "FirstFullLayer"), stage(1, 41, "FirstPhotoLayer"),
    stage(1, 50, "BaseReady"), stage(1, 42, "ZoomInput"), stage(1, 41, "ResponseProxy"),
    stage(2, 30, "Selected"), stage(2, 30, "Selected"), stage(2, 31, "FirstPhotoLayer"),
    stage(2, 34, "BaseReady"), stage(2, 31, "ZoomInput"), stage(2, 39, "ResponseProxy"),
    stage(3, 40, "Selected"), stage(3, 39, "FirstInterimLayer"), stage(3, "bad", "BaseReady"),
    stage(3, 50, "ZoomInput"), stage(3, 51, "ResponseProxy"), stage(3, 52, "ResponseProxy"),
    stage(4, 60, "Selected"), stage(4, 2 ** 53, "FirstThumbnailLayer"),
    stage(4, 61, "BaseReady"), stage(4, 62, "BaseReady"), stage(4, 65, "ZoomInput"),
    stage(4, 66, "ResponseProxy").replace("full-", "loupe-"), "preview_trace dropped=0",
  ];
  const report = gpuiZoomReport([[log, ...trace].join("\n")]);
  assert.equal(report.byFirstLayer.unknown.count, 4);
  assert.equal(report.total.selectedToFirstLayerMs, null);
  assert.equal(report.sessions[0].first.selectedToBaseReadyMs, 0.03);
  assert.equal(report.total.selectedToBaseReadyMs.count, 1);
  assert.equal(report.total.zoomInputToResponseProxyMs.count, 1);
  assert.equal(report.byDelay[50].zoomInputToResponseProxyMs.max, 0.008);
});

test("never fills missing stage markers from a different process or an incomplete trace", () => {
  const win = JSON.parse(windowReport);
  const start = [stage(1, 10, "Selected"), stage(1, 11, "ZoomInput")];
  const end = [stage(1, 12, "FirstPhotoLayer"), stage(1, 13, "BaseReady"), stage(1, 14, "ResponseProxy")];
  const footer = "preview_trace dropped=0";
  win.samples[0].trace = [...start, footer];
  win.samples[1].trace = [...end, footer];
  const complete = [log, ...start, ...end].join("\n");
  for (const source of [JSON.stringify(win), log, complete, complete + "\npreview_trace dropped=1",
    [complete, footer, footer].join("\n")]) {
    const report = gpuiZoomReport([source]);
    assert.equal(report.sessions[0].first.firstLayer, "unknown");
    assert.equal(report.total.selectedToFirstLayerMs, null);
    assert.equal(report.total.selectedToBaseReadyMs, null);
    assert.equal(report.total.zoomInputToResponseProxyMs, null);
  }
  win.samples[1].trace = [...start, ...end, footer];
  assert.equal(gpuiZoomReport([JSON.stringify(win)]).total.selectedToFirstLayerMs.count, 1);
});

test("separates first selections made before and after opening the headless window", () => {
  const marker = "offscreen_zoom_start=after_open\n";
  assert.equal(gpuiZoomReport([log]).offscreenZoomStart, "legacy");
  assert.equal(gpuiZoomReport([marker + log]).offscreenZoomStart, "after_open");
  assert.throws(() => gpuiZoomReport([log, marker + log]), /mix offscreen/);
  assert.throws(() => gpuiZoomReport([marker + marker + log]), /Invalid offscreen/);
  assert.throws(() => gpuiZoomReport([marker.replace("after_open", "invalid") + log]), /Invalid offscreen/);
});

function pairedCapture(count, change = 0) {
  const report = JSON.parse(windowReport);
  report.scenario = "zoom";
  report.files = ["private/a.JPG", "b.TIF", "c.JPG", "d.TIF"];
  report.samples = Array.from({ length: count }, (_, run) => {
    const sample = structuredClone(report.samples[0]);
    sample.run = run;
    sample.measurements.find(row => row.selection === 1 && "viewport_proxy_ms" in row)
      .viewport_proxy_ms += run + change;
    return sample;
  });
  return report;
}

const compare = (...captures) => gpuiZoomReport(captures.map(c => JSON.stringify(c)), "zoom", { compare: true });

test("only replay modes opt in to HIF sharpening with an explicit 1", () => {
  for (const mode of ["zoom", "rapid"]) {
    assert.deepEqual(replayOptions(mode), { hifSharpen: false });
    assert.deepEqual(replayOptions(mode, "0"), { hifSharpen: false });
    assert.deepEqual(replayOptions(mode, "1"), { hifSharpen: true });
    for (const invalid of ["", "true", "false", "2", "01", " 1"]) {
      assert.throws(() => replayOptions(mode, invalid), /OXY_GPUI_HIF_SHARPEN/);
    }
  }
  for (const mode of ["heif", "loop", "preview", "full", "grid", "grid-exit", "scroll"]) {
    assert.equal(replayOptions(mode, "1"), undefined);
    assert.equal(replayOptions(mode, "invalid"), undefined);
  }
});

test("keeps HIF sharpening consistent across window summaries and every compared pair", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  const read = (...reports) => gpuiZoomReport(reports.map(report => JSON.stringify(report)));
  const plain = { ...b, hifSharpen: false };
  const sharp = { ...b, hifSharpen: true };
  assert.ok(!("hifSharpen" in read(a)));
  assert.ok(!("hifSharpen" in compare(a, b)));
  assert.equal(read(plain, a).hifSharpen, false);
  assert.equal(compare(a, plain).hifSharpen, false);
  assert.equal(read(sharp).hifSharpen, true);
  assert.equal(compare({ ...a, hifSharpen: true }, sharp).hifSharpen, true);
  for (const other of [a, plain]) {
    assert.throws(() => read(other, sharp), /mix.*sharpen/i);
    assert.throws(() => compare(sharp, other), /mix.*sharpen/i);
  }
  for (const hifSharpen of [0, 1, "0", "1", null, {}]) {
    assert.throws(() => read({ ...a, hifSharpen }), /hifSharpen/);
  }
});

test("keeps Core preview and Full admission separate before counting comparable zoom pairs", () => {
  const a = pairedCapture(30), b = pairedCapture(30, 1);
  const trace = (loupe, full) => [
    "preview_trace us=1 event=request id=loupe-1",
    `preview_trace us=2 event=${loupe} id=loupe-1 job=7`,
    "preview_trace us=3 event=request id=full-1",
    `preview_trace us=4 event=${full} id=full-1 job=8`,
    "preview_trace dropped=0",
  ];
  for (const sample of [...a.samples, ...b.samples]) sample.trace = trace("hit", "enqueue");
  a.samples[1].trace = trace("enqueue", "enqueue");
  b.samples[2].trace = trace("hit", "hit");
  b.samples[3].trace = trace("join_pending", "join_active");
  b.samples[4].trace = undefined;
  const { count, groups } = compare(a, b).byFormatAndDelay["JPG/0"];
  assert.equal(count, 30);
  assert.deepEqual(groups.map(g => [g.baseline.loupeRequest, g.candidate.loupeRequest, g.candidate.fullRequest,
    g.samples?.length]), [
    ["hit", "hit", "enqueue", 26], ["enqueue", "hit", "enqueue", 1], ["hit", "hit", "hit", 1],
    ["hit", "join_pending", "join_active", 1], ["hit", "unknown", "unknown", 1],
  ]);
  const report = gpuiZoomReport([JSON.stringify(b)]);
  const states = report.byFormatAndDelay["JPG/0"].byCoreRequest;
  assert.equal(states["hit/enqueue"].count, 27);
  assert.equal(states["join_pending/join_active"].count, 1);
  assert.equal(states["unknown/unknown"].count, 1);
  assert.equal(report.sessions[2].first.fullRequest, "hit");
});

function fullTrace(start, ...decode) {
  return [stage(1, 100, "Selected"), ...fitJpeg,
    "preview_trace us=200 event=request id=full-1", "preview_trace us=205 event=hit id=full-1",
    stage(1, 250, start), stage(1, 400, "FullBytesReady"), ...decode,
    stage(1, 3400, "FullPixelsReady storage=Rgb input_bytes=123 pixel_bytes=456"),
    stage(1, 8300, "SelectionEnded"), "preview_trace dropped=0"];
}

test("pairs Full input separately from Core hits and preserves the two decode clocks", () => {
  const a = pairedCapture(30), b = pairedCapture(30, 1);
  const decode = stage(1, 500, "FullDecodeStarted");
  for (const sample of [...a.samples, ...b.samples]) sample.trace = fullTrace("FullValidationStarted", decode);
  b.samples[0].trace = fullTrace("FullReadStarted", stage(1, 800, "FullDecodeStarted"));
  const [changed, stable] = compare(a, b).byFormatAndDelay["JPG/0"].groups;
  assert.equal(stable.samples.length, 29);
  assert.equal(changed.baseline.fullRequest, "hit");
  assert.equal(changed.candidate.fullRequest, "hit");
  assert.equal(changed.baseline.fullInput, "shared");
  assert.equal(changed.candidate.fullInput, "read");
  const [sample] = changed.samples;
  assert.equal(sample.baseline.jpegFitDecodeMs, 4);
  assert.equal(sample.candidate.fullInputMs, 0.15);
  assert.equal(sample.delta.fullDecodeAtMs, 0.3);
  assert.equal(sample.delta.fullDecodeMs, -0.3);
  assert.equal(sample.delta.fullBytesToPixelsMs, 0);
  b.samples[0].trace = fullTrace("FullValidationStarted");
  const [combined] = compare(a, b).byFormatAndDelay["JPG/0"].groups;
  assert.equal(combined.first.baseline.fullDecodeMs, 2.9);
  assert.ok(!("fullDecodeMs" in combined.first.candidate));
  assert.ok(!("fullDecodeMs" in combined.deltaMs));
  assert.equal(combined.baselineMs.jpegFitDecodeMs.count, 30);
  assert.equal(combined.candidateMs.fullBytesToPixelsMs.p50, 3);
});

test("keeps missing and ambiguous Full inputs out of known paired paths", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  a.samples[0].trace = fullTrace("FullReadStarted");
  for (const extra of [stage(1, 250, "FullValidationStarted"), stage(1, 250, "FullReadStarted"),
    stage(1, 399, "FullDecodeStarted"), stage(1, 500, "FullDecodeStarted us=510"),
    "preview_trace us=220 event=request id=full-1", stage(1, 300, "FullBytesReady")]) {
    b.samples[0].trace = fullTrace("FullReadStarted", extra);
    const [group] = compare(a, b).byFormatAndDelay["JPG/0"].groups;
    assert.equal(group.candidate.fullInput, "unknown");
    assert.ok(!("fullInputMs" in group.samples[0].delta));
    assert.equal(group.samples[0].candidate.jpegFitDecodeMs, 4);
  }
  delete b.samples[0].trace;
  const [legacy] = compare(a, b).byFormatAndDelay["JPG/0"].groups;
  assert.equal(legacy.candidate.fullInput, "unknown");
  assert.ok(!("jpegFitDecodeMs" in legacy.samples[0].delta));
});

test("leaves Core admission unknown on ambiguous, reversed or fallback events", () => {
  const full = "preview_trace us=4 event=request id=full-1";
  const hit = "preview_trace us=5 event=hit id=full-1 job=7";
  const loupe = [full, hit].map(line => line.replace("full-1", "loupe-1"));
  for (const lines of [[hit], [hit, full], [full, hit, hit], [full, full, hit],
    [full, hit.replace("us=5", "us=3")], [full, hit.replace("us=5", "us=bad")],
    [full.replace("event=request", "event=heif_request"), full, hit]]) {
    const report = pairedCapture(1);
    report.samples[0].trace = [...loupe, ...lines, "preview_trace dropped=0"];
    const { first } = gpuiZoomReport([JSON.stringify(report)]).sessions[0];
    assert.equal(first.loupeRequest, "hit");
    assert.equal(first.fullRequest, "unknown");
  }
});

test("keeps thumbnail-first, photo-first and untraced TIFF pairs separate", () => {
  const a = pairedCapture(3), b = pairedCapture(3, 1);
  for (const report of [a, b]) {
    report.files[0] = "private/nikon_d850.tif";
    for (const i of [0, 1]) {
      const first = report === b && i === 0 ? "FirstThumbnailLayer" : "FirstPhotoLayer";
      report.samples[i].trace = [stage(1, 100, "Selected"), stage(1, 140, first), "preview_trace dropped=0"];
    }
  }
  const groups = compare(a, b).byFormatAndDelay["TIF/0"].groups;
  assert.deepEqual(groups.map(g => [g.baseline.firstLayer, g.candidate.firstLayer, g.count]),
    [["photo", "thumbnail", 1], ["photo", "photo", 1], ["unknown", "unknown", 1]]);
  const byLayer = gpuiZoomReport([JSON.stringify(b)]).byFormatAndDelay["TIF/0"].byFirstLayer;
  assert.equal(byLayer.thumbnail.response.count, 1);
  assert.equal(byLayer.photo.response.count, 1);
  assert.equal(byLayer.unknown.response.count, 1);
});

test("only compares layer times from fully instrumented pairs", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  const layer = report => report.samples[0].measurements.find(row => "response_proxy_ms" in row);
  const delta = () => compare(a, b).byFormatAndDelay["JPG/0"].groups[0].samples[0].delta;
  layer(b).response_layer_ms = 4;
  assert.ok(!("layerToResponseMs" in delta()));
  layer(a).response_layer_ms = 7;
  assert.equal(delta().responseLayerMs, -3);
  assert.equal(delta().layerToResponseMs, 3);
});

test("pairs saved GPUI windows by capture and run, keeping short samples and changes at input", () => {
  const a = pairedCapture(2), b = pairedCapture(2, 4);
  const input = b.samples[0].measurements.find(row => "input_ms" in row);
  Object.assign(input, { base: "true", focus_ready: "true", viewport_ready: "false" });
  b.samples[0].measurements.push({ sample: 1, preview_reused: "true" });
  const result = compare(a, b, pairedCapture(1, 2), pairedCapture(1, -1));
  assert.equal(result.sessionPairs, 3);
  assert.equal(result.count, 12);
  assert.ok(!JSON.stringify(result).includes("private"));
  assert.ok(!JSON.stringify(result).includes('"p95"'));
  const first = result.byFormatAndDelay["JPG/0"];
  assert.equal(first.candidate.focusReadyRate, null);
  assert.equal(first.candidate.targetUnknown, 2);
  const [changed, stable] = first.groups;
  assert.deepEqual([changed.baseline.base, changed.candidate.base, changed.candidate.preview], [false, true, "reused"]);
  assert.equal(changed.baseline.targetUnknown, 1);
  assert.equal(changed.baseline.focusReadyRate, null);
  assert.equal(changed.candidate.focusReadyRate, 1);
  assert.equal(changed.candidate.viewportReadyRate, 0);
  assert.equal(changed.samples[0].candidate.focusReady, true);
  assert.deepEqual(stable.samples.map(row => [row.session, row.selection, row.delta.viewport]),
    [[2, 1, 4], [3, 1, -3]]);
  assert.equal(result.byFormatAndDelay["TIF/500"].candidate.fullReadyRate, 1);
});

test("counts missing and unknown target coverage separately for each paired arm", () => {
  const a = pairedCapture(3), b = pairedCapture(3, 1);
  const input = sample => sample.measurements.find(row => row.delay_ms === 50);
  Object.assign(input(a.samples[0]), { focus_ready: "true", viewport_ready: "false" });
  Object.assign(input(a.samples[1]), { focus_ready: "unknown", viewport_ready: "unknown" });
  for (const sample of b.samples) Object.assign(input(sample), { focus_ready: "true", viewport_ready: "true" });
  const { baseline, candidate, samples } = compare(a, b).byFormatAndDelay["TIF/50"].groups[0];
  assert.equal(samples.length, 3);
  assert.deepEqual([baseline.focusReady, baseline.viewportReady, baseline.targetUnknown], [1, 0, 2]);
  assert.deepEqual([baseline.focusReadyRate, baseline.viewportReadyRate], [null, null]);
  assert.deepEqual([candidate.focusReadyRate, candidate.viewportReadyRate, candidate.targetUnknown], [1, 1, 0]);
  assert.equal(baseline.fullReadyRate, 0);
});

test("preserves opposing readiness changes across matched preview states after summarizing", () => {
  const a = pairedCapture(60), b = pairedCapture(60, 1);
  for (const report of [a, b]) {
    for (const { run, measurements } of report.samples) {
      const reused = run % 2 === 0;
      const ready = String(run >= 2 && reused === (report === a));
      const input = measurements.find(row => row.delay_ms === 0);
      Object.assign(input, { base: "true", focus_ready: ready, viewport_ready: ready });
      measurements.find(row => "viewport_proxy_ms" in row).viewport_proxy_ms = report === a ? 25 : 26;
      measurements.unshift({ sample: 1, preview_reused: String(reused) });
    }
  }
  const result = compare(a, b).byFormatAndDelay["JPG/0"];
  assert.equal(result.baseline.viewportReadyRate, 29 / 60);
  assert.deepEqual(result.baseline, result.candidate);
  assert.deepEqual(result.groups.map(g => [g.baseline.preview, g.count, "samples" in g]),
    [["reused", 30, false], ["notReused", 30, false]]);
  for (const key of ["focusReadyRate", "viewportReadyRate"]) {
    assert.deepEqual(result.groups.map(g => [g.baseline[key], g.candidate[key]]), [[29 / 30, 0], [0, 29 / 30]]);
  }
});

test("requires both thirty operations and three sessions per matched state, preserving tails", () => {
  const group = n => compare(pairedCapture(n), pairedCapture(n, 2)).byFormatAndDelay["JPG/0"].groups[0];
  assert.equal(group(29).samples.length, 29);
  const enough = group(30);
  assert.equal(enough.sessionPairs, 30);
  assert.deepEqual(enough.deltaMs.viewport, { count: 30, p50: 2, p95: 2, max: 2 });
  assert.equal(enough.first.session, 1);
  assert.equal(enough.slowest.candidate.viewport.session, 30);
  const many = change => {
    const report = pairedCapture(2, change);
    report.files = Array(15).fill(report.files).flat();
    for (const sample of report.samples) {
      const rows = sample.measurements.slice(1, 21);
      sample.measurements = Array.from({ length: 15 }, (_, n) =>
        rows.map(row => ({ ...row, selection: row.selection + 4 * n }))).flat();
      sample.measurements.push({ leases: 0, reads: 0 });
    }
    return report;
  };
  const sparse = compare(many(0), many(1)).byFormatAndDelay["JPG/0"].groups[0];
  assert.equal(sparse.sessionPairs, 2);
  assert.equal(sparse.samples.length, 30);
  assert.ok(!("deltaMs" in sparse));
});

test("matches displays at input and at the response layer even before first layout", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  const setDisplay = capture => {
    const rows = capture.samples[0].measurements;
    const input = rows.find(row => "input_ms" in row);
    const response = rows.find(row => "response_proxy_ms" in row);
    Object.assign(input, { window_pt: "1080x720", input_view_pt: "0x0", input_scale: 1, refresh_ns: 16666667 });
    response.layer_view_pt = "574x480";
    return { input, response };
  };
  setDisplay(a).input.input_view_pt = 0;
  assert.throws(() => compare(a, b), /Different GPUI displays/);
  const { input, response } = setDisplay(b);
  assert.deepEqual(compare(a, b).displays, [{ selection: 1, windowPt: "1080x720",
    inputViewPt: "0x0", layerViewPt: "574x480", scale: 1, refreshNs: 16666667 }]);
  for (const [row, key, changed] of [[input, "input_view_pt", "574x480"], [input, "window_pt", "1080x721"],
    [input, "input_scale", 2], [input, "refresh_ns", 8333333], [input, "refresh_ns", "unknown"],
    [response, "layer_view_pt", "574x481"]]) {
    const original = row[key];
    row[key] = changed;
    assert.throws(() => compare(a, b), /Different GPUI displays at selection 1/);
    row[key] = original;
  }
  for (const invalid of [{ input_view_pt: "0x481" }, { window_pt: "bad" }, { input_scale: 0 },
    { refresh_ns: undefined }, { refresh_ns: -1 }]) {
    const copy = structuredClone(b);
    Object.assign(setDisplay(copy).input, invalid);
    assert.throws(() => compare(a, copy), /Invalid GPUI display/);
  }
  a.samples[0].measurements.push({ sample: 1, scale: 2 });
  assert.throws(() => compare(a, b), /window scales/);
});

test("rejects conflicting GPUI window scales in comparisons while allowing missing preview samples", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  a.samples[0].measurements.unshift({ sample: 1, scale: 1.25 });
  assert.equal(compare(a, b).sessionPairs, 1);
  const preview = { sample: 1, scale: 1.25 };
  b.samples[0].measurements.unshift(preview);
  assert.equal(compare(a, b).sessionPairs, 1);
  preview.scale = 2;
  assert.throws(() => compare(a, b), /scale/);
  assert.throws(() => compare(a, pairedCapture(1, 2), pairedCapture(1, 3), b), /scale/);
  assert.equal(gpuiZoomReport([a, b].map(report => JSON.stringify(report))).sessions.length, 2);
});

test("rejects invalid recorded GPUI scales without requiring the field on older captures", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  const preview = { sample: 1 };
  a.samples[0].measurements.unshift(preview);
  assert.equal(compare(a, b).sessionPairs, 1);
  for (const value of [0, -1, null, "2"]) {
    preview.scale = value;
    assert.throws(() => compare(a, b), /scale/);
  }
});

test("never compares mismatched or incomplete window captures", () => {
  const a = pairedCapture(1), b = pairedCapture(1, 1);
  assert.throws(() => compare(a), /pairs/);
  assert.throws(() => compare(a, a), /distinct/);
  assert.throws(() => compare(a, pairedCapture(2)), /runs/);
  assert.throws(() => compare(a, b, pairedCapture(2), pairedCapture(2, 3)), /Repeated/);
  assert.throws(() => compare(a, { ...b, files: b.files.toReversed() }), /matching/);
  assert.throws(() => compare(a, { ...b, scenario: undefined }), /scenario/);
  assert.throws(() => gpuiZoomReport([log, log + "\n"], "zoom", { compare: true }), /window/);
  for (const trace of [[], ["preview_trace dropped=3"]]) {
    const lost = structuredClone(b);
    lost.samples[0].trace = trace;
    assert.throws(() => compare(a, lost), /trace/);
  }
  b.samples[0].measurements.pop();
  assert.throws(() => compare(a, b), /leases/);
});

test("keeps the final navigation target and each direction of a paired pan", () => {
  const record = (rows, scenario) => gpuiZoomReport(rows, scenario, { compare: true });
  const faster = stepRows.map(row => row.pan_step === 2 ? { ...row, pan_proxy_ms: 6.98 } : row);
  const pan = record([panWindow(stepRows, "pan-step"), panWindow(faster, "pan-step")], "pan-step");
  const delta = pan.byFormatAndDelay["JPG/0"].groups[0].samples[0].delta;
  assert.deepEqual([delta.panOut, delta.panBack, delta.fitPreview, delta.rezoom], [0, -0.02, 0, 0]);

  const tour = change => JSON.stringify({ mode: "rapid", scenario: "tour", files: ["a.JPG", "b.RAF", "c.TIF"],
    samples: [{ run: 0, measurements: [...rapid.map(row => row.selection === 3 ? row :
      { ...row, leave_ms: row.leave_ms + 500 + change }), { leases: 0, reads: 0 }] }] });
  const result = record([tour(0), tour(1)], "tour");
  assert.equal(result.count, 1);
  assert.equal(result.byFormatAndDelay["TIF/0"].groups[0].samples[0].selection, 3);
});

test("reports a memory pressure subscription without inferring normal pressure or mixing runs", () => {
  const saved = JSON.parse(windowReport);
  const trace = ["preview_trace us=7 event=memory_pressure stage=subscribed", "preview_trace dropped=0"];
  saved.samples[0].trace = trace;
  const [first, second] = gpuiZoomReport([JSON.stringify(saved)]).sessions;
  assert.deepEqual(first.resources.memoryPressure, [{ stage: "subscribed", traceUs: 7 }]);
  assert.equal(second.resources.memoryPressure, undefined);
  const offscreen = gpuiZoomReport([[log, ...trace].join("\n")]);
  assert.deepEqual(offscreen.sessions[0].resources.memoryPressure, first.resources.memoryPressure);
});

test("reports decode budget snapshots per process without adding them to the frame or encoded bytes", () => {
  const saved = JSON.parse(windowReport);
  saved.samples[0].trace = [
    "preview_trace event=decode_budget pool=conversion slot_limit=2 byte_limit=100 active=0 active_bytes=0 peak_active=2 peak_bytes=90 active_at_peak_bytes=1",
    "preview_trace event=decode_budget pool=pixel_input slot_limit=1 byte_limit=500 active=0 active_bytes=0 peak_active=1 peak_bytes=450 active_at_peak_bytes=1",
    "preview_trace dropped=0",
  ];
  const [first, second] = gpuiZoomReport([JSON.stringify(saved)]).sessions;
  assert.equal(first.resources.decodeBudgets.conversion.peakBytes, 90);
  assert.equal(first.resources.decodeBudgets.pixelInput.peakBytes, 450);
  assert.equal(first.resources.retainedBytes, null);
  assert.equal(first.resources.peakEncodedBytes, undefined);
  assert.equal(second.resources.decodeBudgets, undefined);
  const offscreen = gpuiZoomReport([[log, ...saved.samples[0].trace].join("\n")]);
  assert.deepEqual(offscreen.sessions[0].resources.decodeBudgets, first.resources.decodeBudgets);
});
