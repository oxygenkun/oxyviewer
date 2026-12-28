import assert from "node:assert/strict";
import test from "node:test";
import { slowPanSteps, zoomSamples } from "./perf-e2e.mjs";
import { zoomReport } from "./zoom-report.mjs";
import { checkWindowDisplay } from "./gpui-display.mjs";

test("GPUI only stops for a confirmed lock on the active macOS console", () => {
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
    response: 0, focus: 12, visible: 12, full: 35 });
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
  assert.equal(report.byDelay[0].fullReady, 0);
  assert.equal(report.byFormatAndDelay["ARW/50"].fullReady, 1);
  assert.equal(report.byDelay[50].responseWithoutBase, null);
  assert.equal(report.sessions[1].samples[0].visible, 23);
  assert.equal(JSON.stringify(report).includes("one.HIF"), false);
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
