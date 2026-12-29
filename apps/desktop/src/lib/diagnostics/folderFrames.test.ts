import { afterEach, expect, it, vi } from "vitest";
import { observeFolderFrames } from "./folderFrames";
import { activatePerfProbe, perfMark } from "./perfProbe";

afterEach(() => {
  vi.unstubAllGlobals();
  vi.restoreAllMocks();
});

function frames() {
  let tick: (() => void) | undefined;
  vi.stubGlobal("requestAnimationFrame", (callback: () => void) => { tick = callback; return 1; });
  vi.stubGlobal("cancelAnimationFrame", () => { tick = undefined; });
  const now = vi.spyOn(performance, "now");
  activatePerfProbe();
  return (at: number) => {
    now.mockReturnValue(at);
    tick?.();
    return Boolean(tick);
  };
}

it("keeps the first hot stall, independent retirement peaks and the longest slice", () => {
  const tick = frames();
  const probe = observeFolderFrames();
  tick(20);
  tick(37);
  perfMark("thumbnail:retired", { retiringUrls: 10, retiringBytes: 320 });
  perfMark("thumbnail:retired", { retiringUrls: 8, retiringBytes: 640 });
  perfMark("thumbnail:cleared", { elapsedMs: 2 });
  perfMark("thumbnail:revoke-slice", { elapsedMs: 1 });
  perfMark("thumbnail:revoke-slice", { elapsedMs: 0 });
  perfMark("folder-thumbnails:warmed");
  tick(87);
  tick(103);
  expect(probe.report()).toEqual({
    loading: {
      count: 1, p50Ms: 17, p95Ms: 17, maxMs: 17,
      longest: { startMs: 20, endMs: 37 },
      overTwoFrames60Hz: 0, overTwoFrames120Hz: 1, over50Ms: 0,
    },
    warm: {
      count: 2, p50Ms: 16, p95Ms: 50, maxMs: 50,
      longest: { startMs: 37, endMs: 87 },
      overTwoFrames60Hz: 1, overTwoFrames120Hz: 1, over50Ms: 0,
    },
    peakRetiringUrls: 10, peakRetiringBytes: 640, longestClearMs: 2, longestRevokeMs: 1,
  });
  expect(tick(200)).toBe(false);
});

it("does not report zero latency when callbacks are missing or work was cancelled", () => {
  const tick = frames();
  const probe = observeFolderFrames();
  tick(5);
  perfMark("folder-switch:settling");
  expect(tick(6)).toBe(false);
  probe.stop();
  perfMark("thumbnail:retired", { retiringUrls: 1, retiringBytes: 30 });
  expect(tick(7)).toBe(false);
  expect(probe.report()).toMatchObject({
    loading: { count: 0, maxMs: null, longest: null, over50Ms: 0 }, warm: { count: 0, p95Ms: null },
    peakRetiringUrls: 0, longestRevokeMs: null,
  });
});

it("counts every gap strictly above each reference budget", () => {
  const tick = frames();
  const probe = observeFolderFrames();
  tick(0);
  tick(2000 / 60);
  tick(90);
  tick(150);
  expect(probe.report().loading).toMatchObject({
    count: 3, longest: { startMs: 90, endMs: 150 }, overTwoFrames60Hz: 2, overTwoFrames120Hz: 3, over50Ms: 2,
  });
});
