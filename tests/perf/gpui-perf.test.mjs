import assert from "node:assert/strict";
import { existsSync, mkdtempSync, readFileSync, rmSync, writeFileSync } from "node:fs";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { runGpuiPerf } from "./gpui-perf.mjs";
import { gpuiZoomReport } from "./gpui-zoom-report.mjs";

const zoom = `selection=1 delay_ms=0 input_ms=1 base=false full_ready=false
selection=1 response_proxy_ms=10
selection=1 focus_proxy_ms=20
selection=1 viewport_proxy_ms=25
selection=1 leave_ms=80 cancelled=false
leases=0 reads=0
smoke complete: 1 previews
core stopped`;
const ok = { stdout: zoom, stderr: "", status: 0, signal: null, resident: [] };

function fixture(t, scenario = "zoom") {
  const reports = mkdtempSync(join(tmpdir(), "gpui-batch-"));
  t.after(() => rmSync(reports, { recursive: true, force: true }));
  t.mock.method(console, "log", () => {});
  const path = join(reports, "gpui-" + scenario + ".json");
  return { reports, path, failed: () => JSON.parse(readFileSync(path + ".failed")) };
}

test("GPUI keeps the last complete report and separates timeout evidence from successful samples", async t => {
  const { reports, path, failed } = fixture(t);
  const args = ["zoom", "3", "a.jpg"];
  writeFileSync(path, "previous");
  let seen = 0;
  const measure = () => {
    assert.equal(readFileSync(path, "utf8"), "previous");
    if (++seen === 1) return ok;
    return { ...ok, stopped: "timeout", timeoutMs: 80000, status: null, signal: "SIGTERM",
      stdout: "selection=1 delay_ms=0 input_ms=1", resident: [{ bytes: 1024 }] };
  };
  await assert.rejects(runGpuiPerf(args, { reports, measure }), /timeout/);
  assert.equal(seen, 2);
  assert.equal(readFileSync(path, "utf8"), "previous");
  const batch = failed();
  assert.deepEqual([batch.mode, batch.scenario, batch.files, batch.requestedRuns], ["zoom", "zoom", ["a.jpg"], 3]);
  assert.deepEqual([batch.failure, batch.signal, batch.timeoutMs], ["timeout", "SIGTERM", 80000]);
  assert.deepEqual([batch.run, batch.variant, batch.completedSamples.length], [1, "A", 1]);
  assert.equal(batch.measurements[0].input_ms, 1);
  assert.equal(batch.resident[0].bytes, 1024);
  assert.throws(() => gpuiZoomReport([JSON.stringify(batch)]), /matching/);
  await runGpuiPerf(args, { reports, measure: () => ok });
  const json = readFileSync(path, "utf8");
  assert.deepEqual(JSON.parse(json).samples.map(s => s.run), [0, 1, 2]);
  assert.equal(gpuiZoomReport([json]).total.count, 3);
  assert.deepEqual(failed(), batch);
});

test("GPUI saves a pre-layout viewport without parsing it as hexadecimal", async t => {
  const { reports, path } = fixture(t);
  const stdout = zoom.replace("input_ms=1", "input_ms=1 window_pt=1080x720 input_view_pt=0x0 input_scale=1 refresh_ns=16666667")
    .replace("response_proxy_ms=10", "response_proxy_ms=10 layer_view_pt=574x480");
  await runGpuiPerf(["zoom", "1", "a.jpg"], { reports, measure: () => ({ ...ok, stdout }) });
  const [input, response] = JSON.parse(readFileSync(path)).samples[0].measurements;
  assert.equal(input.input_view_pt, "0x0");
  assert.equal(input.refresh_ns, 16666667);
  assert.equal(response.layer_view_pt, "574x480");
});

test("GPUI distinguishes child signals, runner interrupts, stalled windows and missing frames", async t => {
  const { reports, path, failed } = fixture(t);
  for (const [failure, changes] of [
    ["signal", { status: null, signal: "SIGTERM" }],
    ["SIGINT", { stopped: "SIGINT" }],
    ["displayLocked", { stopped: "displayLocked", signal: "SIGTERM" }],
    ["zoom_stall", { stdout: "zoom_stall=1" }],
    ["invalidReplay", { stdout: zoom.replace("selection=1 focus", "selection=2 focus") }],
    ["invalidReplay", { stdout: zoom.replace("leases=0", "leases=1") }],
    ["missingCompletion", { stdout: zoom.replace("1 previews", "2 previews") }],
  ]) {
    await assert.rejects(runGpuiPerf(["zoom", "1", "a.jpg"], { reports, measure: () => ({ ...ok, ...changes }) }));
    assert.equal(failed().failure, failure);
    assert.equal(failed().displayLocked, failure === "displayLocked" ? true : undefined);
    assert.ok(!existsSync(path));
  }
});

test("GPUI accepts repeated selections during a tour and excludes them from sequential zoom", async t => {
  const { reports, failed } = fixture(t);
  const measure = () => ({ ...ok, stdout: "reselect=1 after_ms=501\n" + zoom });
  const args = ["1", "a.jpg", "a.jpg"];
  await assert.rejects(runGpuiPerf(["zoom", ...args], { reports, measure }), /reselections/);
  assert.equal(failed().failure, "invalidReplay");
  await runGpuiPerf(["tour", ...args], { reports, measure });
  const tour = readFileSync(join(reports, "gpui-tour.json"), "utf8");
  assert.equal(gpuiZoomReport([tour], "tour").total.count, 1);
});

test("an interrupted HEIF pair cannot be published as a completed run", async t => {
  const { reports, path, failed } = fixture(t, "heif");
  const measure = ({ variant }) => {
    if (variant === "sharpened") throw new Error("launch failed");
    return { ...ok, stdout: `metadata=1 full=1 media_opens=1 delivery=tiles
metadata=2 full=2 media_opens=0 delivery=artifact
leases=0 reads=0
smoke complete: 2 previews
core stopped` };
  };
  await assert.rejects(runGpuiPerf(["heif", "1", "a.HIF"], { reports, measure }), /launch failed/);
  assert.equal(existsSync(path), false);
  const batch = failed();
  assert.deepEqual([batch.failure, batch.run, batch.variant], ["launch", 0, "sharpened"]);
  assert.equal(batch.completedSamples[0].variant, "plain");
});
