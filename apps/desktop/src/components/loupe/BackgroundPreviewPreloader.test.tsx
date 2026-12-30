// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { holdDirectoryWarmup } from "@/lib/preview/directoryWarmup";
import { BackgroundPreviewPreloader } from "./BackgroundPreviewPreloader";
import type { AssetSummary } from "@/types";

const mock = vi.hoisted(() => ({ ready: new Set<string>(), generation: 0, preload: vi.fn() }));
vi.mock("@/lib/api", () => ({ preloadAssetThumbnail: mock.preload }));
vi.mock("@/lib/cache/folderThumbnailCache", () => ({
  getFolderThumbnail: (asset: AssetSummary) => mock.ready.has(asset.id) ? {} : undefined,
  folderThumbnailKey: (asset: AssetSummary) => asset.id,
  useFolderThumbnailGeneration: () => mock.generation,
}));
let root: ReturnType<typeof createRoot>;
const assets = ["a", "b", "c"].map((id) => ({ id, name: id } as AssetSummary));
const jobs: Array<{ id: string; signal: AbortSignal; finish: () => void; fail: () => void }> = [];
const render = async (...pages: AssetSummary[][]) => {
  await act(async () => root.render(<BackgroundPreviewPreloader pages={pages} />));
};
const advance = async (ms = 200) => { await act(async () => vi.advanceTimersByTimeAsync(ms)); };
beforeEach(() => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  mock.ready.clear();
  mock.generation = 0;
  jobs.length = 0;
  mock.preload.mockReset().mockImplementation((asset: AssetSummary, signal: AbortSignal) => new Promise<void>((resolve, reject) => {
    signal.addEventListener("abort", () => reject(signal.reason), { once: true });
    jobs.push({ id: asset.id, signal,
      finish: () => { mock.ready.add(asset.id); resolve(); },
      fail: () => reject(new Error("Unreadable file")),
    });
  }));
  root = createRoot(document.createElement("div"));
});
afterEach(async () => {
  await act(async () => root.unmount());
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("warms ordinary off-screen files after the first paint and continues through appended pages", async () => {
  await render(assets.slice(0, 2));
  expect(mock.preload).not.toHaveBeenCalled();
  await advance();
  expect(jobs.map((job) => job.id)).toEqual(["a"]);
  await render(assets);
  expect(jobs[0].signal.aborted).toBe(false);
  await act(async () => jobs[0].finish());
  await advance();
  expect(jobs.map((job) => job.id)).toEqual(["a", "b"]);
  await act(async () => jobs[1].finish());
  await advance();
  expect(jobs.map((job) => job.id)).toEqual(["a", "b", "c"]);
  await act(async () => jobs[2].finish());
  await advance();
  expect(mock.preload).toHaveBeenCalledTimes(3);
});

it("skips retained thumbnails and aborts work leaving the candidate directory", async () => {
  mock.ready.add("a");
  await render(assets);
  await advance();
  expect(jobs[0].id).toBe("b");
  await render([assets[2]]);
  await advance();
  expect(jobs[0].signal.aborted).toBe(true);
  expect(jobs[1].id).toBe("c");
});

it("restarts warming after explicit cache invalidation", async () => {
  mock.ready.add("a");
  await render([assets[0]]);
  await advance();
  expect(jobs).toHaveLength(0);
  mock.ready.clear();
  mock.generation += 1;
  await render([assets[0]]);
  await advance();
  expect(jobs[0].id).toBe("a");
});

it("resumes an appended page without looking up retained prefix keys again", async () => {
  const first = assets.slice(0, 2);
  mock.ready.add("a");
  mock.ready.add("b");
  await render(first);
  mock.ready.clear();
  await render(first, [assets[2]]);
  await advance();
  expect(jobs.map(job => job.id)).toEqual(["c"]);
  await render([assets[0], assets[1]], [assets[2]]);
  await act(async () => jobs[0].finish());
  await advance();
  expect(jobs[1].id).toBe("a");
});

it("follows a moved remote job and cancels it when only that page leaves", async () => {
  const [first, appended, remote] = assets.map(asset => [asset]);
  mock.ready.add("a");
  await render(first, remote);
  await advance();
  expect(jobs[0].id).toBe("c");
  mock.ready.clear();
  await render(first, appended, remote);
  expect(jobs[0].signal.aborted).toBe(false);
  await render(first, appended);
  expect(jobs[0].signal.aborted).toBe(true);
  await advance();
  expect(jobs.map(job => job.id)).toEqual(["c", "b"]);
});

it("preserves the first candidate across a strict effect remount", async () => {
  await act(async () => root.render(<StrictMode><BackgroundPreviewPreloader pages={[assets]} /></StrictMode>));
  await advance();
  expect(jobs.map(job => job.id)).toEqual(["a"]);
});

it("waits at dispatch during zoom and preserves the queued candidate and current reader", async () => {
  await render(assets);
  const resume = holdDirectoryWarmup();
  await advance();
  expect(jobs).toHaveLength(0);
  resume();
  await advance(0);
  expect(jobs[0].id).toBe("a");
  holdDirectoryWarmup();
  expect(jobs[0].signal.aborted).toBe(false);
  await act(async () => jobs[0].finish());
  await advance(499);
  expect(jobs).toHaveLength(1);
  await advance(1);
  expect(jobs[1].id).toBe("b");
});

it("keeps the same candidate paused when a layout replaces a zoom hold synchronously", async () => {
  await render(assets);
  const release = holdDirectoryWarmup();
  await advance();
  release();
  const next = holdDirectoryWarmup();
  await advance(0);
  const duringReplacement = jobs.length;
  next();
  await advance();
  expect(duringReplacement).toBe(0);
  expect(jobs.map(job => job.id)).toEqual(["a"]);
});

it("caps a continuous zoom hold at 500 ms even when its owner changes", async () => {
  await render(assets);
  const release = holdDirectoryWarmup();
  await advance(400);
  release();
  const next = holdDirectoryWarmup();
  await advance(99);
  const beforeDeadline = jobs.length;
  await advance(1);
  next();
  expect(beforeDeadline).toBe(0);
  expect(jobs.map(job => job.id)).toEqual(["a"]);
});

it("never submits an aborted candidate while waiting for a replacement zoom hold", async () => {
  await render(assets);
  const release = holdDirectoryWarmup();
  await advance();
  release();
  const next = holdDirectoryWarmup();
  await render([assets[2]]);
  next();
  await advance();
  expect(jobs.map(job => job.id)).toEqual(["c"]);
});
