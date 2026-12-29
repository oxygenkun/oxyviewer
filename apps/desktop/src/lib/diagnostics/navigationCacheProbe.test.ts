// @vitest-environment jsdom
import { afterEach, expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { runRawReturnProbe } from "./navigationCacheProbe";
import { activatePerfProbe, perfMark, perfSnapshot } from "./perfProbe";

const mocks = vi.hoisted(() => ({ select: vi.fn(), setState: vi.fn(), projection: vi.fn() }));
vi.mock("@/store", () => ({ useWorkspaceStore: {
  getState: () => ({ select: mocks.select }), setState: mocks.setState,
} }));
vi.mock("@/lib/projection/imageProjection", () => ({ getImageProjection: mocks.projection }));
vi.mock("@/lib/cache/browserImageCache", () => ({}));

afterEach(() => {
  vi.useRealTimers();
  vi.resetAllMocks();
  document.body.replaceChildren();
});

function replay(fault?: string) {
  activatePerfProbe();
  const raw = { id: "a", name: "a.ARW", path: "a.ARW", kind: "raw" } as AssetSummary;
  const jpeg = { id: "b", name: "b.JPG", kind: "jpeg" } as AssetSummary;
  const layer = document.createElement("div");
  layer.className = "loupe__render";
  layer.innerHTML = '<div class="thumbnail"><img></div>';
  const image = layer.querySelector("img")!;
  Object.defineProperties(image, { complete: { value: true }, naturalWidth: { value: 1616 } });
  document.body.append(layer);
  let returning = false;
  mocks.select.mockImplementation((id: string) => {
    if (id === jpeg.id) {
      if (fault !== "missed B") layer.dataset.assetId = id;
      if (fault === "late upgrade") mocks.projection.mockReturnValue({ status: "ready", validAt: 1,
        result: { satisfaction: "satisfied" } });
      returning = true;
      return;
    }
    layer.dataset.assetId = id;
    const full = returning || fault === "no Interim";
    const url = full ? "https://fixture/full" : "https://fixture/interim";
    if (!returning || fault !== "stale image") image.src = url;
    layer.dataset.fullReady = String(full);
    mocks.projection.mockReturnValue({
      status: "ready", sourceRevision: "same", validAt: returning && fault !== "old job" ? 2 : 1,
      result: { url, satisfaction: full ? "satisfied" : "interim",
        imageFacts: { source: { origin: full ? "rawSensor" : "embeddedPreview" } } },
    });
    const detail = { assetName: raw.name, level: "full", priority: "loupe" };
    perfMark("preview:queued", { ...detail, requestId: returning ? "new" : "first",
      priority: returning && fault === "preload" ? "preload" : "loupe" });
    perfMark("preview:result", detail);
  });
  return runRawReturnProbe([jpeg, raw], new AbortController().signal);
}

it("requires a displayed RAW Interim, a separate JPEG commit and a fresh developed Full", async () => {
  const start = perfSnapshot().length;
  await replay();
  expect(mocks.select.mock.calls).toEqual([["a"], ["b"], ["a"]]);
  expect(mocks.setState).toHaveBeenCalledWith(expect.objectContaining({ fullPredecodeCount: 0 }));
  expect(perfSnapshot().slice(start).filter(mark => mark.name.startsWith("navigation:")).map(mark => mark.detail))
    .toEqual([{ validAt: 1 }, { requestId: "first" }, { validAt: 2, requestId: "new" }]);
});

it.each([
  ["no Interim", "Missed RAW Interim"],
  ["missed B", "JPEG selection"],
  ["late upgrade", "already ended"],
  ["old job", "new Full request"],
  ["preload", "new Full request"],
  ["stale image", "did not display developed Full"],
])("rejects %s", async (fault, reason) => {
  vi.useFakeTimers();
  const result = expect(replay(fault)).rejects.toThrow(reason);
  await vi.runAllTimersAsync();
  await result;
});
