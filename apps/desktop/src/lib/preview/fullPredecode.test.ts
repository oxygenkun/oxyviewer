import { beforeEach, expect, it, vi } from "vitest";
import { acceptImageProjection, clearImageProjections, invalidateImageAsset } from "@/lib/projection/imageProjection";
import type { AssetSummary, PreviewResult } from "@/types";

const mocks = vi.hoisted(() => ({ generated: vi.fn(), renew: vi.fn(), preload: vi.fn(), loading: vi.fn(), release: vi.fn() }));
vi.mock("@/lib/api", () => ({ generatedPreview: mocks.generated, previewUrl: () => undefined, renewMediaResource: mocks.renew }));
vi.mock("@/lib/cache/browserImageCache", () => ({
  canPreloadBrowserImage: () => true, isBrowserImageReady: () => false, hasLeasedBrowserImage: () => false,
  isBrowserImagePreloading: mocks.loading, preloadBrowserImage: mocks.preload,
  clearBrowserImageResources: vi.fn(), discardBrowserImageResource: vi.fn(),
}));
vi.mock("@/lib/cache/mediaResourceLease", () => ({ retainMediaResource: () => mocks.release,
  mediaResourceOwners: () => ({ count: 1 }), releaseUnretainedMediaResource: vi.fn() }));
const asset = { id: "raw", path: "/raw", kind: "raw" } as AssetSummary;
const preloadSource = { sourceRevision: "one", validAt: 1 };
function publish(ready: boolean, path = asset.path, validAt = 1) {
  const url = ready ? "full" : "interim";
  const result = {
    path: "camera.jpg", width: 640, height: 480, kind: "embedded", renderLevel: "full",
    satisfaction: ready ? "satisfied" : "interim",
    resource: { resourceId: url + "-id", url, mediaType: "image/jpeg" },
  } as const;
  acceptImageProjection({
    path, level: "full", status: ready ? "ready" : "loading", sourceRevision: "one",
    validAt, stateRevision: ready ? 2 : 1, result,
  });
  return { ...result, url } as PreviewResult;
}
beforeEach(() => {
  vi.clearAllMocks();
  clearImageProjections();
  const interim = publish(false);
  mocks.generated.mockResolvedValue({ ...interim, preloadSource });
  mocks.renew.mockResolvedValue(true);
  mocks.preload.mockResolvedValue(undefined);
});
it("holds the sequential slot through an interim RAW result and browser decode", async () => {
  const { predecodeFullImage } = await import("./fullPredecode");
  const loading = predecodeFullImage(asset, new AbortController().signal);
  await Promise.resolve();
  expect(mocks.preload).not.toHaveBeenCalled();
  publish(true, "/unrelated");
  await Promise.resolve();
  expect(mocks.preload).not.toHaveBeenCalled();
  const full = publish(true);
  await loading;
  expect(mocks.generated).toHaveBeenCalledWith(asset, "full", expect.any(AbortSignal), "preload");
  expect(mocks.preload).toHaveBeenCalledWith("full", expect.any(AbortSignal), "full-id", full);
  expect(mocks.release).toHaveBeenCalledOnce();
});
it("releases the slot when an interim request is invalidated", async () => {
  const { predecodeFullImage } = await import("./fullPredecode");
  const loading = predecodeFullImage(asset, new AbortController().signal);
  const rejected = expect(loading).rejects.toThrow("invalidated");
  await Promise.resolve();
  clearImageProjections();
  await rejected;
  expect(mocks.preload).not.toHaveBeenCalled();
});
it("rejects a different Full request's upgrade for the same RAW source", async () => {
  const { predecodeFullImage } = await import("./fullPredecode");
  const loading = predecodeFullImage(asset, new AbortController().signal);
  const rejected = expect(loading).rejects.toThrow("invalidated");
  await Promise.resolve();
  publish(true, asset.path, 2);
  await rejected;
  expect(mocks.renew).not.toHaveBeenCalled();
  expect(mocks.preload).not.toHaveBeenCalled();
});
it("cancels an interim waiter without accepting its eventual result", async () => {
  const { predecodeFullImage } = await import("./fullPredecode");
  const controller = new AbortController();
  const loading = predecodeFullImage(asset, controller.signal);
  const rejected = expect(loading).rejects.toBeDefined();
  await Promise.resolve();
  controller.abort();
  await rejected;
  publish(true);
  expect(mocks.preload).not.toHaveBeenCalled();
});

it("does not start speculative decode after a Full disappears during renewal", async () => {
  const { predecodeFullImage } = await import("./fullPredecode");
  const full = publish(true);
  mocks.generated.mockResolvedValue({ ...full, preloadSource });
  mocks.renew.mockImplementationOnce(async () => {
    invalidateImageAsset(asset.path);
    return true;
  });
  await predecodeFullImage(asset, new AbortController().signal);
  expect(mocks.preload).not.toHaveBeenCalled();
  expect(mocks.release).toHaveBeenCalledOnce();
});

it("only hands off the browser consumer for the current published URL", async () => {
  const { canContinueFullPredecode } = await import("./fullPredecode");
  const { signal } = new AbortController();
  mocks.loading.mockImplementation((url, owner) => url === "full" && owner === signal);
  expect(canContinueFullPredecode(asset, signal)).toBe(false);
  publish(true);
  expect(canContinueFullPredecode(asset, signal)).toBe(true);
  expect(canContinueFullPredecode(asset, new AbortController().signal)).toBe(false);
  invalidateImageAsset(asset.path);
  expect(canContinueFullPredecode(asset, signal)).toBe(false);
});
