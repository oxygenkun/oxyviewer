import assert from "node:assert/strict";
import test from "node:test";
import { slowPanSteps, zoomSamples } from "./perf-e2e.mjs";

function sample(selection = 1, file = "one.HIF", delay = 0) {
  const mark = (stage, detail) => ({ name: `zoom:${stage}`, detail: { selection, ...detail } });
  return [
    mark("select", { assetName: file }),
    mark("input", { delay, base: true, focusReady: false }),
    mark("response", { elapsed: 0 }),
    mark("focus", { elapsed: 12 }),
    mark("visible", { elapsed: 12 }),
    mark("viewport", { elapsed: 35, full: true, actual: true, correct: true }),
  ];
}

test("short zoom runs keep same-frame milestones and individual selections", () => {
  const marks = [...sample(), { name: "image:loaded" }, ...sample(2, "two.ARW", 50)];
  const rows = zoomSamples(marks, ["one.HIF", "two.ARW"]);
  assert.deepEqual(rows[0], { file: "one.HIF", delay: 0, base: true, focusReady: false,
    response: 0, focus: 12, visible: 12, full: 35 });
  assert.equal(rows[1].file, "two.ARW");
});

test("missing, stale, reordered or incorrect measurements fail the smoke check", () => {
  for (const breakSample of [
    marks => marks.splice(3, 1),
    marks => marks[4] = marks[3],
    marks => marks[2].detail.selection = 2,
    marks => marks[0].detail.assetName = "other.HIF",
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
