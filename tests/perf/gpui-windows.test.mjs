import { test } from "node:test";
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { PassThrough } from "node:stream";
import { observeWindows, recordWindowsSample } from "./gpui-windows.mjs";

test("GPU usage is per viewer and per adapter, preserving zero and absent counters", () => {
  const report = { gpu: [] };
  const emit = gpu => recordWindowsSample(report, JSON.stringify({ elapsedMs: 110, gpu }), 0, 12);
  emit(null);
  emit([{ Name: "pid_123_luid_0", DedicatedUsage: 3000 }]);
  emit([
    { Name: "pid_12_luid_0", DedicatedUsage: 0, SharedUsage: 400 },
    { Name: "pid_12_luid_1", DedicatedUsage: 120, SharedUsage: null },
  ]);
  assert.deepEqual(report.gpu, [
    { elapsedMs: 110, adapters: null },
    { elapsedMs: 110, adapters: null },
    { elapsedMs: 110, adapters: [
      { instance: "pid_12_luid_0", dedicatedBytes: 0, sharedBytes: 400 },
      { instance: "pid_12_luid_1", dedicatedBytes: 120, sharedBytes: null },
    ] },
  ]);
});

test("one observer drains split output and records final CPU separately", async () => {
  const child = new EventEmitter();
  child.stdout = new PassThrough();
  const finish = observeWindows(12, 100, () => 2, () => child);
  const row = { elapsedMs: 320, bytes: 1024, peakWorkingSet: 4096, user: 0.1, kernel: 0 };
  const seconds = { wall: 0.5, user: 0.2, kernel: 0.05 };
  child.stdout.write("bad line\r\n" + JSON.stringify(row) + "\r\n{\"seconds\":");
  const result = finish();
  child.stdout.end(JSON.stringify(seconds) + "}\r\n");
  child.emit("close", 0);
  assert.deepEqual(await result, { resident: [{ ...row, delivered: 2 }], gpu: [], seconds });
});

test("missing observer has no invented readings", async () => {
  const child = new EventEmitter();
  child.stdout = new PassThrough();
  const finish = observeWindows(12, 100, () => 0, () => child);
  child.emit("error", new Error("unavailable"));
  assert.deepEqual(await finish(), { resident: [], gpu: [], seconds: null });
});
