import assert from "node:assert/strict";
import test from "node:test";
import { checkReplaySetup, slowPanSteps, zoomSamples } from "./perf-e2e.mjs";
import { zoomReport } from "./zoom-report.mjs";
import { checkWindowDisplay, watchWindowProgress } from "./window-display.mjs";

test("Window checks only stop for a confirmed lock on the active macOS console", () => {
  const locked = { kCGSSessionOnConsoleKey: true, CGSSessionScreenIsLocked: true };
  const read = users => () => JSON.stringify(users);
  assert.throws(() => checkWindowDisplay("darwin", read([null, locked])), /display locked/);
  checkWindowDisplay("darwin", read([
    { ...locked, kCGSSessionOnConsoleKey: false },
    { ...locked, CGSSessionScreenIsLocked: false },
  ]));
  checkWindowDisplay("darwin", () => "invalid");
  checkWindowDisplay("darwin", () => { throw new Error("probe unavailable"); });
  let calls = 0;
  checkWindowDisplay("linux", () => { calls++; });
  assert.equal(calls, 0);
});

test("GPUI rechecks a quiet window after dwell and stops once on a confirmed lock", t => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  let bytes = 0, queries = 0, interrupted = 0;
  const run = tool => {
    if (tool === "/usr/sbin/ioreg") return "";
    queries++;
    if (queries === 1) throw new Error("missing console state");
    return JSON.stringify([{ kCGSSessionOnConsoleKey: true, CGSSessionScreenIsLocked: queries > 2 }]);
  };
  const dwellMs = 2000;
  const interval = 5000 + dwellMs;
  const cancel = watchWindowProgress(() => bytes, () => interrupted++, { platform: "darwin", run, dwellMs });
  bytes++;
  t.mock.timers.tick(2 * interval - 1);
  assert.equal(queries, 0);
  t.mock.timers.tick(interval + 1);
  assert.equal(queries, 2);
  assert.equal(interrupted, 0);
  t.mock.timers.tick(3 * interval);
  assert.equal(queries, 3);
  assert.equal(interrupted, 1);
  cancel();
});

test("GPUI leaves other platforms, exited viewers and completed runs alone", t => {
  t.mock.timers.enable({ apis: ["setInterval"] });
  let queries = 0, samples = 0;
  const run = () => { queries++; };
  const progress = () => { samples++; return 0; };
  watchWindowProgress(progress, assert.fail, { platform: "linux", run })();
  assert.equal(samples, 0);
  watchWindowProgress(progress, assert.fail, { platform: "darwin", run })();
  watchWindowProgress(() => null, assert.fail, { platform: "darwin", run });
  t.mock.timers.tick(15000);
  assert.equal(samples, 1);
  assert.equal(queries, 0);
});

test("rejects a file filter on the scenario-wide completion mark before opening the window", () => {
  const scenario = { resourceStress: "filmstrip-scroll", awaitMarks: ["resource:stress-complete"] };
  let checks = 0;
  const check = () => { checks++; };
  assert.throws(() => checkReplaySetup({ ...scenario, selectName: "A.ARW" }, check), /remove selectName/);
  assert.equal(checks, 0);
  checkReplaySetup(scenario, check);
  assert.equal(checks, 1);
  checkReplaySetup({ selectName: "A.ARW", awaitMarks: ["image:loaded"] }, check);
});

test("WebView checks for a locked console before zoom, mixed browsing and scroll replays", () => {
  const locked = () => { throw new Error("display locked"); };
  for (const resourceStress of ["loupe-early", "loupe-tour", "loupe-rapid", "loupe-pan", "loupe-zoom",
    "mixed-control", "mixed-browse", "filmstrip-scroll", "grid-scroll"]) {
    assert.throws(() => checkReplaySetup({ resourceStress }, locked), /display locked/);
  }
  checkReplaySetup({}, locked);
  checkReplaySetup({ resourceStress: "folder-thumbnails" }, locked);
});

function sample(selection = 1, file = "one.HIF", delay = 0) {
  const mark = (stage, detail) => ({ name: `zoom:${stage}`, detail: { selection, ...detail } });
  return [
    mark("select", { assetName: file }),
    mark("input", { delay, base: true, focusReady: false, fullReady: false }),
    mark("response", { elapsed: 0 }),
    mark("focus", { elapsed: 12 }),
    mark("visible", { elapsed: 12 }),
    mark("viewport", { elapsed: 35, full: true, actual: true, correct: true }),
  ];
}

test("short zoom runs keep same-frame milestones and individual selections", () => {
  const marks = [...sample(), { name: "image:loaded" }, ...sample(2, "two.ARW", 50)];
  const rows = zoomSamples(marks, ["one.HIF", "two.ARW"]);
  assert.deepEqual(rows[0], { file: "one.HIF", delay: 0, base: true, focusReady: false, fullReady: false,
    selectedToInputMs: null, response: 0, focus: 12, visible: 12, full: 35 });
  assert.equal(rows[1].file, "two.ARW");
});

test("missing, stale, reordered or incorrect measurements fail the smoke check", () => {
  for (const breakSample of [
    marks => marks.splice(3, 1),
    marks => marks[4] = marks[3],
    marks => marks[2].detail.selection = 2,
    marks => marks[0].detail.assetName = "other.HIF",
    marks => delete marks[1].detail.fullReady,
    marks => marks[3].detail.elapsed = 18,
    marks => marks[4].detail.elapsed = null,
    marks => marks[5].detail.correct = false,
  ]) {
    const marks = sample();
    breakSample(marks);
    assert.throws(() => zoomSamples(marks, ["one.HIF"]));
  }
});

test("pan checks require all five successful positions for each selection", () => {
  const moves = ["corner", "reverse", "center", "fit", "again"].map((name, i) => ({
    name: `zoom:${name}`, detail: { selection: 1, elapsed: 20 - i, correct: true },
  }));
  const files = ["one.HIF"];
  const check = () => zoomSamples([...sample(), ...moves], files, true);
  assert.equal(check()[0].again, 16);
  moves[4].detail.correct = false;
  assert.throws(check);
  moves[4].detail.correct = true;
  moves[4].detail.elapsed = NaN;
  assert.throws(check);
  moves.pop();
  assert.throws(check);
});

test("slow pan steps retain frame timing when present and accept older geometry-only reports", () => {
  const marks = [...sample(),
    { name: "zoom:corner", detail: { selection: 1, elapsed: 195, correct: true } },
    { name: "zoom:reverse", detail: { selection: 1, elapsed: 2000 / 60, correct: true } },
    { name: "zoom:center", detail: { selection: 1, elapsed: 16, correct: true } },
    { name: "zoom:fit", detail: { selection: 1, elapsed: 95, correct: true,
      dispatchMs: 1, firstFrameMs: 78, frames: 2 } },
    { name: "zoom:again", detail: { selection: 1, elapsed: 17, correct: true } },
  ];
  assert.equal(zoomSamples(marks, ["one.HIF"], true)[0].corner, 195);
  assert.deepEqual(slowPanSteps(marks), [
    { selection: 1, step: "corner", elapsed: 195 },
    { selection: 1, step: "fit", elapsed: 95, dispatchMs: 1, firstFrameMs: 78, frames: 2 },
  ]);
});

function session(generatedAt) {
  return { scenario: "local", generatedAt, userAgent: "test", marks: [
    ...sample(), ...sample(2, "two.ARW", 50),
    { name: "resource:stress-complete", detail: { mode: "loupe-early" } },
    { name: "harness:done", detail: { reason: "complete" } },
  ] };
}

test("offline zoom reports separate missing bases, focus, visible coverage and Full by session and input", () => {
  const a = session("a");
  const b = session("b");
  a.marks[1].detail.base = false;
  b.marks[1].detail.focusReady = true;
  b.marks[4].detail.elapsed = 23;
  b.marks[7].detail.fullReady = true;
  const report = zoomReport([a, b]);
  assert.deepEqual(report.total.responseWithBase, { count: 3, p50: 0, p95: 0, max: 0 });
  assert.equal(report.total.responseWithoutBase.count, 1);
  assert.equal(report.total.focus.p95, 12);
  assert.equal(report.total.visible.p95, 23);
  assert.equal(report.total.full.p95, 35);
  assert.equal(report.byDelay[0].focusReady, 1);
  assert.equal(report.byDelay[0].focusReadyRate, 0.5);
  assert.equal(report.byDelay[0].fullReady, 0);
  assert.equal(report.byFormatAndDelay["ARW/50"].fullReady, 1);
  assert.equal(report.byFormatAndDelay["ARW/50"].fullReadyRate, 0.5);
  assert.equal(report.byDelay[50].responseWithoutBase, null);
  assert.equal(report.sessions[1].samples[0].visible, 23);
  assert.equal(JSON.stringify(report).includes("one.HIF"), false);
});

test("keeps actual WebView input times independent of planned delays and omits unavailable durations", () => {
  const a = session("a");
  const b = session("b");
  a.marks[1].detail.inputMs = 31;
  b.marks[1].detail.inputMs = 0;
  b.marks[7].detail.inputMs = -1;
  const report = zoomReport([a, b]);
  assert.deepEqual(report.byDelay[0].selectedToInputMs, { count: 2, p50: 0, p95: 31, max: 31 });
  assert.equal(report.byFormatAndDelay["ARW/50"].selectedToInputMs, null);
  assert.equal(report.total.selectedToInputMs.count, 2);
  assert.equal(report.sessions[0].samples[0].selectedToInputMs, 31);
  assert.equal(report.sessions[1].samples[1].selectedToInputMs, null);
});

test("distinguishes a slow first callback at Full from later frames waiting for pixels", () => {
  const a = session("a");
  const b = session("b");
  for (const [i, full, firstFrameMs, frames] of [[0, true, 155, 1], [6, false, 21, 3]]) {
    Object.assign(a.marks[i + 1].detail, { base: full, fullReady: full, focusReady: full });
    Object.assign(a.marks[i + 2].detail, { firstFrameMs, frames, dispatchMs: 0 });
    for (let j = 2; j <= 5; j++) a.marks[i + j].detail.elapsed = 155;
  }
  Object.assign(b.marks[2].detail, { firstFrameMs: 9, frames: 1, dispatchMs: 1 });
  const report = zoomReport([a, b]);
  assert.equal(report.byReadiness.full.firstFrameMs.max, 155);
  assert.equal(report.byReadiness.full.afterFirstFrameMs.max, 0);
  assert.equal(report.byReadiness.withoutBase.afterFirstFrameMs.max, 134);
  assert.equal(report.byReadiness.baseBeforeFull.firstFrameMs, null);
  assert.equal(report.total.dispatchMs.count, 2);
  assert.equal(report.sessions[0].samples[1].frames, 3);
  assert.equal(report.total.responseWithBase.count, 3);
});

test("offline zoom reports retain timings and flag failed loads even with a correct final frame", () => {
  const a = session("a");
  a.marks.splice(2, 0,
    { name: "image:error", t: 1, detail: { assetName: "two.ARW", stage: "thumbnail", large: false } },
    { name: "heif:incomplete-tiles", t: 2, detail: { assetName: "other.HIF" } });
  const report = zoomReport([a, session("b")]);
  assert.equal(report.errorCount, 2);
  assert.equal(report.sessions[0].errors[0].photo, 2);
  assert.equal(report.sessions[0].errors[1].photo, null);
  assert.equal(report.total.count, 4);
});

test("HEIF listener, startup and delivery failures survive recovery, deliberate cancellation does not fail zoom", () => {
  const report = session("recovery");
  const failures = ["listen-failed", "start-failed", "artifact-failed", "backend-failed", "tile-error"];
  for (const event of [...failures, "backend-cancelled", "cleanup"]) {
    report.marks.push({ name: "heif:" + event, t: 1, detail: { assetName: "one.HIF" } });
  }
  assert.deepEqual(zoomReport([report]).sessions[0].errors.map(error => error.name),
    failures.map(event => "heif:" + event));
});

test("offline zoom reports reject mixed, repeated and incomplete sessions", () => {
  assert.throws(() => zoomReport([{ ...session("a"), scenario: "zoom-smoke" }]), /sample count/);
  for (const change of [
    run => run.generatedAt = "a",
    run => run.scenario = "other",
    run => run.userAgent = "other",
    run => run.marks.at(-2).detail.mode = "loupe-pan",
    run => run.marks.at(-1).detail.reason = "timeout",
    run => run.marks.splice(6, 6),
    run => run.marks[6].detail.assetName = "other.ARW",
  ]) {
    const b = session("b");
    change(b);
    assert.throws(() => zoomReport([session("a"), b]));
  }
});

function tileSession() {
  const report = session("tiles");
  const [select, input, , focus, visible] = report.marks;
  select.t = 10;
  input.t = 20;
  focus.t = visible.t = 32;
  Object.assign(focus.detail, { source: "tiles", generation: 9, drawnAt: 19 });
  Object.assign(visible.detail, { source: "tiles", generation: 9, drawnAt: 31 });
  const tile = (name, t, generation = 9) => ({
    name: "heif:" + name, t, detail: { generation, requestId: "private-id", assetName: "one.HIF" },
  });
  report.marks.push(tile("listen-start", 3), tile("decode-requested", 4), tile("decode-session", 6),
    tile("session-ready", 7), tile("base-painted", 8), tile("base-painted", 10),
    tile("first-tile-ready", 15), tile("first-tile-drawn", 20), tile("first-tile-painted", 40),
    tile("backend-complete", 45), tile("all-tiles-painted", 54), tile("cleanup", 60),
    tile("first-tile-ready", 2, 8));
  report.nativeLines = [
    "preview_trace us=100000 event=heif_request id=private-id generation=9",
    "preview_trace us=100200 event=session_start id=private-id",
    "preview_trace us=100500 event=heif_attempt id=private-id",
    "preview_trace us=104500 event=heif_first_tile id=private-id",
    "preview_trace us=109500 event=heif_complete id=private-id wait_ms=0 decode_ms=4 publish_ms=5",
    "preview_trace dropped=0",
  ];
  return report;
}

const tileDetails = report => zoomReport([report]).sessions[0].samples[0].tiles;

test("WebView keeps native cancellation, withdrawal and shared tile release separate from cleanup", () => {
  const report = tileSession();
  report.nativeLines.splice(-1, 0,
    "preview_trace us=100300 event=heif_store id=private-id session=heif-32 generation=9 access=Shared",
    "preview_trace us=124000 event=cancel_request id=private-id changed=true",
    "preview_trace us=129000 event=session_end id=private-id cancelled=true cancelled_us=Some(123000)");
  const tiles = tileDetails(report);
  assert.equal(tiles.fullFrameToCleanupMs, 6);
  assert.equal(tiles.native.requestToCancelMs, 23);
  assert.equal(tiles.native.cancelToEndMs, 6);
  assert.deepEqual(tiles.native.withdrawal, { requestToWithdrawalUs: 24000, changed: true });
  assert.equal(tiles.native.tileStore.requestToReleaseMs, null);
  report.nativeLines.splice(-1, 0,
    "preview_trace us=188000 event=heif_store_released session=heif-32 generation=9 reason=replaced discarded=8");
  assert.deepEqual(tileDetails(report).native.tileStore,
    { access: "Shared", requestToReleaseMs: 88, reason: "replaced", discarded: 8 });
  assert.ok(!/private-id|heif-32/.test(JSON.stringify(zoomReport([report]))));
  report.nativeLines[report.nativeLines.length - 3] = report.nativeLines.at(-3).replace("123000", "130000");
  assert.ok(!("cancelToEndMs" in tileDetails(report).native));
});

test("WebView uses the drawn generation and keeps native durations in the producer clock", () => {
  const report = tileSession();
  assert.deepEqual(tileDetails(report), {
    generation: 9, listenToRequestMs: 1, requestToSessionMs: 3, requestToFirstBaseMs: 4,
    requestToFirstTileMs: 11, firstTileToDrawMs: 5, focusDrawToFrameMs: 13,
    visibleDrawToFrameMs: 1, focusDrawnBeforeInput: true, backendToFullFrameMs: 9,
    fullFrameToCleanupMs: 6, native: { attempts: 1, gateWaitMs: 0, decodeMs: 4, publishMs: 5,
      startToAttemptMs: 0.3, attemptToFirstTileMs: 4, cancelled: null },
  });
  assert.ok(!JSON.stringify(zoomReport([report])).includes("private-id"));
  assert.equal(tileDetails(session("old")), null);
});

test("WebView rejects ambiguous generations and does not pair partial or wrong native traces", () => {
  for (const change of [
    report => report.marks[4].detail.generation++,
    report => report.marks.find(m => m.name === "heif:decode-session").detail.requestId = "other",
    report => report.marks.push(report.marks.find(m => m.name === "heif:decode-requested")),
  ]) {
    const report = tileSession();
    change(report);
    assert.equal(tileDetails(report), null);
  }
  for (const change of [
    lines => lines.pop(),
    lines => lines.push("preview_trace dropped=0"),
    lines => lines[0] = lines[0].replace("generation=9", "generation=10"),
    lines => lines[0] = lines[0].replace("private-id", "other"),
    lines => lines[5] = "preview_trace dropped=2",
  ]) {
    const report = tileSession();
    change(report.nativeLines);
    assert.equal(tileDetails(report).native, null);
    assert.equal(tileDetails(report).visibleDrawToFrameMs, 1);
  }
});

function mixedSession(mode = "mixed-browse") {
  const progress = stage => ({ name: "mixed:progress", detail: { stage, processed: mode === "mixed-control" ? 0 : 80,
    stale: false, indexing: false, running: false, cancelled: false, failed: 0 } });
  const poll = (positionMs, paused) => ({ name: "video:poll",
    detail: { id: 3, name: "playback.y4m", muted: true, ended: false, positionMs, paused } });
  const photos = Array.from({ length: 30 }, (_, i) => sample(i + 1, i + ".NEF", [0, 50, 150, 500][i % 4]));
  const marks = [
    progress("start"), ...photos.slice(0, 4).flat(), progress("before-video"), { name: "mixed:video" },
    poll(0, false), poll(250, false), poll(300, true), poll(300, true), poll(3000, true), poll(3250, false),
    { name: "video:released", detail: { id: 3 } }, { name: "video:closed", detail: { assetName: "playback.y4m" } },
    progress("after-video"), ...photos.slice(4).flat(), { name: "video:released", detail: { id: 4 } },
    progress("after-zoom"), { name: "resource:stress-complete", detail: { mode } },
    { name: "harness:done", detail: { reason: "complete" } },
  ];
  return { ...session("mix"), marks: marks.map((m, i) => ({ ...m, t: i * 10 })) };
}

test("mixed zoom sessions keep playback polls and background completion separate", () => {
  for (const mode of ["mixed-control", "mixed-browse"]) {
    const report = zoomReport([mixedSession(mode)]);
    const { mixed } = report.sessions[0];
    assert.equal(report.total.count, 30);
    assert.equal(mixed.firstProgressPollMs, 20);
    assert.equal(mixed.releaseMs, 70);
    assert.equal(mixed.otherReleases, 1);
    assert.equal(mixed.progress.at(-1).processed, mode === "mixed-control" ? 0 : 80);
  }
});

test("mixed reports allow delayed background drain and isolate runs that reopened the video", () => {
  const clean = mixedSession();
  clean.generatedAt = "no-reopen";
  clean.marks = clean.marks.filter(m => m.detail?.id !== 4);
  const end = clean.marks.at(-3);
  clean.marks.splice(-2, 0, { ...end, detail: { ...end.detail, stage: "draining" } });
  end.detail.indexing = true;
  const { mixed } = zoomReport([clean]).sessions[0];
  assert.equal(mixed.otherReleases, 0);
  assert.equal(mixed.progress.at(-1).stage, "draining");
  assert.throws(() => zoomReport([clean, mixedSession()]), /video session counts/);
});

test("mixed zoom cannot hide an incomplete scan, wrong session or missing video handoff", () => {
  for (const change of [
    marks => marks.find(m => m.name === "video:released").detail.id++,
    marks => marks.find(m => m.detail?.positionMs === 3000).detail.paused = false,
    marks => marks.find(m => m.detail?.positionMs === 3250).detail.muted = false,
    marks => marks.find(m => m.name === "video:closed").t = 0,
    marks => marks.find(m => m.detail?.stage === "before-video").detail.failed++,
    marks => marks.at(-3).detail.stale = true,
    marks => marks.at(-3).detail.indexing = true,
    marks => marks.at(-3).detail.running = true,
    marks => marks.splice(1, 0, marks.splice(25, 1)[0]),
    marks => marks.splice(-10, 6),
  ]) {
    const run = mixedSession();
    change(run.marks);
    assert.throws(() => zoomReport([run]));
  }
});

function ordinaryReport() {
  const report = session("ordinary");
  const marks = report.marks;
  Object.assign(marks[6].detail, { tracksFullRequest: true });
  marks[7].t = 78;
  marks[11].t = 102;
  marks[11].detail.fullValidAt = 43;
  const request = { selection: 2, priority: "loupe", level: "full", requestId: "selected-id" };
  marks.unshift({ name: "preview:queued", t: 75, detail: request });
  marks.push({ name: "preview:result", t: 81, detail: { ...request, validAt: 43, satisfaction: "satisfied" } });
  report.nativeLines = [
    "preview_trace us=100 event=request id=neighbor-id level=Full priority=Preload",
    "preview_trace us=300 event=start job=43 level=Full priority=Loupe",
    "preview_trace us=330 event=enqueue id=neighbor-id job=43 queued_us=200",
    "preview_trace us=900 event=media_return job=43 source_us=Some(310) decode_us=Some(400)",
    "preview_trace us=950 event=end job=43 cancelled=false",
    "preview_trace us=8000 event=request id=selected-id level=Full priority=Loupe",
    "preview_trace us=8020 event=hit id=selected-id job=43",
    "preview_trace dropped=0",
  ];
  return report;
}

const fullRequests = report => zoomReport([report]).sessions[0].samples[1].fullRequests;

test("attributes a Full hit to a separate preload job without adding its cost to the selected request", () => {
  const report = ordinaryReport();
  assert.deepEqual(fullRequests(report), [{
    queuedToResultMs: 6, queuedToCancelMs: null, interim: false, resultToFullFrameMs: 21,
    resultBeforeInputMs: null, inputToResultMs: 3,
    native: { job: 43, resource: null, admission: "hit", admissionUs: 20, producer: {
      origin: "neighbor", queueUs: 100, startToSourceUs: 10, startToDecodeUs: 100,
      mediaUs: 600, workerUs: 650, cancelled: false,
    } },
  }]);
  assert.doesNotMatch(JSON.stringify(fullRequests(report)), /selected-id|neighbor-id/);
  report.marks = report.marks.filter(mark => !mark.name.startsWith("preview:"));
  assert.deepEqual(fullRequests(report), []);
  assert.equal(fullRequests(session("old")), null);
});

test("a late interim or cancelled Full never establishes time to the displayed frame", () => {
  const report = ordinaryReport();
  report.nativeLines[5] = report.nativeLines[5].replace("8000", "340");
  report.nativeLines[6] = "preview_trace us=360 event=join_active id=selected-id job=43";
  const result = report.marks.at(-1);
  result.detail.satisfaction = "interim";
  report.marks.push({ name: "preview:cancel", t: 93, detail: { requestId: "selected-id", selection: 2 } });
  const [row] = fullRequests(report);
  assert.equal(row.native.admission, "join_active");
  assert.equal(row.queuedToCancelMs, 18);
  assert.equal(row.interim, true);
  assert.equal(row.resultToFullFrameMs, null);
  result.detail.satisfaction = "satisfied";
  result.detail.validAt = 44;
  assert.equal(fullRequests(report)[0].native, null);
  assert.equal(fullRequests(report)[0].resultToFullFrameMs, null);
  result.detail.selection = 1;
  assert.deepEqual(fullRequests(report), [null]);
});

test("ordinary Full skips ambiguous jobs and incomplete traces", () => {
  for (const row of [0, 1, 2, 3, 4, 5, 6, 7]) {
    const report = ordinaryReport();
    report.nativeLines.push(report.nativeLines[row]);
    const { native } = fullRequests(report)[0];
    if (row === 0) assert.equal(native.producer.origin, "unknown");
    else assert.equal(native, null);
  }
  const report = ordinaryReport();
  report.nativeLines[7] = "preview_trace dropped=3";
  assert.equal(fullRequests(report)[0].native, null);
});

test("a Full hit follows the returned pin history even if the producer used another resource", () => {
  const report = ordinaryReport();
  const lines = report.nativeLines;
  lines[4] += " serial=Some(1)";
  lines[6] += " serial=Some(2)";
  lines.splice(-1, 0, "preview_trace us=1 event=lease_begin",
    "preview_trace us=8400 event=lease serial=1 action=Released",
    "preview_trace us=8100 event=lease serial=2 action=Read(7)",
    "preview_trace us=8200 event=lease serial=2 action=Released",
    "preview_trace us=8300 event=lease serial=2 action=Unpinned(7)");
  assert.deepEqual(fullRequests(report)[0].native.resource,
    { openPins: 0, requestToLastReleaseUs: 200, requestToLastUnpinUs: 300 });
  lines.splice(-1, 0, "preview_trace us=8800 event=lease serial=2 action=Renewed",
    "preview_trace us=8900 event=lease serial=2 action=Read(8)");
  assert.deepEqual(fullRequests(report)[0].native.resource,
    { openPins: 1, requestToLastReleaseUs: null, requestToLastUnpinUs: null });
});

test("reports each Full retry and distinguishes an early result from a late viewport", () => {
  const report = ordinaryReport();
  const [queued] = report.marks;
  report.marks.find(m => m.name === "zoom:input" && m.detail.selection === 2).t = 98;
  report.marks.push({ ...queued, t: 110, detail: { ...queued.detail, requestId: "second" } });
  const [initial, retry] = fullRequests(report);
  assert.equal(initial.resultBeforeInputMs, 17);
  assert.equal(initial.inputToResultMs, null);
  assert.equal(retry.queuedToResultMs, null);
  assert.equal(retry.native, null);
});

function checkDonorCoverage(link, ...donorEvents) {
  const report = ordinaryReport();
  report.nativeLines.splice(0, 7,
    "preview_trace us=100 event=request id=neighbor-id level=Full priority=Preload",
    "preview_trace us=300 event=start job=42 level=Full priority=Preload",
    "preview_trace us=330 event=enqueue id=neighbor-id job=42 queued_us=200",
    "preview_trace us=800 event=request id=selected-id level=Full priority=Loupe",
    "preview_trace us=810 event=enqueue id=selected-id job=43 queued_us=810",
    "preview_trace us=850 event=start job=43 level=Full priority=Loupe",
    ...donorEvents,
    "preview_trace us=990 event=end job=43 accepted=true serial=Some(8) cancelled=false " + link);
  const detail = () => zoomReport([report]).sessions[0].neighborFull;
  assert.equal(detail().confirmed.starts, 1);
  assert.equal(detail().confirmed.cancelled, 1);
  delete report.marks.find(mark => mark.name === "zoom:viewport" && mark.detail.selection === 2).detail.fullValidAt;
  assert.equal(detail().confirmed.starts, 0);
  assert.equal(detail().unconfirmed.starts, 1);
}

test("a RAW donor counts once only after the new job has a matching viewport", () => {
  checkDonorCoverage("reused_raw_job=42",
    "preview_trace us=950 event=end job=42 cancelled=true first_decode_us=Some(400)");
});

test("an HSP donor counts once only after the new job has a matching viewport", () => {
  checkDonorCoverage("reused_hsp_job=42",
    "preview_trace us=920 event=media_return job=42 outcome=cancelled decode_us=Some(400)",
    "preview_trace us=950 event=end job=42 cancelled=true accepted=false",
    "preview_trace us=970 event=media_return job=43 outcome=ok decode_us=None serial=Some(8)");
});

test("a cancelled neighbor can still supply a verified frame and a different job can populate disk only", () => {
  const report = ordinaryReport();
  const lines = report.nativeLines;
  lines[4] = lines[4].replace("cancelled=false", "cancelled=true");
  lines.splice(-1, 0, "preview_trace us=1 event=lease_begin",
    "preview_trace us=3000 event=request id=far level=Full priority=Preload",
    "preview_trace us=3100 event=enqueue id=far job=44 queued_us=3100",
    "preview_trace us=3400 event=start job=44 level=Full priority=Preload",
    "preview_trace us=3800 event=media_return job=44 serial=Some(9) read_bytes=Some(1234)",
    "preview_trace us=4000 event=end job=44 cancelled=false",
    "preview_trace us=4200 event=lease serial=9 action=CacheWritten(10)");
  const detail = () => zoomReport([report]).sessions[0].neighborFull;
  assert.deepEqual(detail(), {
    confirmed: { starts: 1, cancelled: 1, written: 0, readSamples: 0, readBytes: null,
      workerUs: { count: 1, p50: 650, p95: 650, max: 650 } },
    unconfirmed: { starts: 1, cancelled: 0, written: 1, readSamples: 1, readBytes: 1234,
      workerUs: { count: 1, p50: 600, p95: 600, max: 600 } },
  });
  const [queued] = report.marks;
  const result = report.marks.at(-1);
  for (const event of [queued, result]) report.marks.push({ ...event, detail: { ...event.detail, requestId: "retry" } });
  lines.splice(-1, 0, "preview_trace us=9000 event=request id=retry level=Full priority=Loupe",
    "preview_trace us=9100 event=hit id=retry job=43");
  assert.equal(detail().confirmed.starts, 1);
  delete report.marks.find(m => m.name === "zoom:viewport" && m.detail.selection === 2).detail.fullValidAt;
  assert.equal(detail().confirmed.starts, 0);
  assert.equal(detail().unconfirmed.starts, 2);
  report.nativeLines = [];
  assert.equal(detail(), null);
});
