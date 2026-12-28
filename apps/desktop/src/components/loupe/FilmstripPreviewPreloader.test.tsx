// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { protectBrowserImages } from "@/lib/cache/browserImageCache";
import { acceptImageProjection, clearImageProjections } from "@/lib/projection/imageProjection";
import { FilmstripPreviewPreloader } from "./FilmstripPreviewPreloader";
import type { AssetSummary } from "@/types";

const preload = vi.hoisted(() => vi.fn(() => new Promise<void>(() => {})));
vi.mock("@/lib/preview/loupePreload", () => ({ preloadAssetLoupeBase: preload }));
vi.mock("@/lib/preview/previewQueue", () => ({ browserImageWorkerCount: 4 }));
vi.mock("@/lib/cache/browserImageCache", () => ({
  protectBrowserImages: vi.fn(),
  clearBrowserImageResources: vi.fn(),
}));
vi.mock("@/lib/api", () => ({ previewUrl: () => undefined }));

it("updates protection only for the first five paths and detaches on unmount", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const assets = Array.from({ length: 6 }, (_, i) => ({ id: String(i), path: String(i) } as AssetSummary));
  const publish = (path: string) => acceptImageProjection({
    path, level: "full", status: "ready", sourceRevision: "1", stateRevision: 1, validAt: 1,
    result: { path, width: 640, height: 480, kind: "embedded", renderLevel: "full" },
  });
  try {
    await act(async () => root.render(<FilmstripPreviewPreloader assets={assets} />));
    vi.mocked(protectBrowserImages).mockClear();
    publish("5");
    expect(protectBrowserImages).not.toHaveBeenCalled();
    publish("4");
    expect(protectBrowserImages).toHaveBeenLastCalledWith(["4"]);
    await act(async () => root.render(<FilmstripPreviewPreloader assets={assets.slice(1)} />));
    expect(protectBrowserImages).toHaveBeenLastCalledWith(["4", "5"]);
    await act(async () => root.unmount());
    publish("3");
    expect(protectBrowserImages).toHaveBeenLastCalledWith([]);
  } finally {
    clearImageProjections();
    preload.mockClear();
    vi.unstubAllGlobals();
  }
});

it("keeps shared neighbors in flight and cancels only assets leaving the window", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  const root = createRoot(document.createElement("div"));
  const asset = (id: string) => ({ id, path: id, modifiedAtMs: 1, name: id } as AssetSummary);
  const a = asset("a"), b = asset("b"), c = asset("c");
  const render = (assets: AssetSummary[]) => act(async () => root.render(
    <StrictMode><FilmstripPreviewPreloader assets={assets} /></StrictMode>,
  ));
  try {
    await render([a, b]);
    expect(preload).toHaveBeenCalledTimes(2);
    const aSignal = (preload.mock.calls[0] as unknown as [AssetSummary, number, AbortSignal])[2];
    const bSignal = (preload.mock.calls[1] as unknown as [AssetSummary, number, AbortSignal])[2];
    await render([a, b]);
    expect(preload).toHaveBeenCalledTimes(2);
    expect(aSignal.aborted).toBe(false);
    await render([b, c]);
    expect(aSignal.aborted).toBe(true);
    expect(bSignal.aborted).toBe(false);
    expect(preload).toHaveBeenCalledTimes(3);
    await act(async () => root.unmount());
    expect(bSignal.aborted).toBe(true);
  } finally {
    vi.unstubAllGlobals();
  }
});

it("refreshes a size-only revision without cancelling the other filmstrip requests", async () => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  preload.mockClear();
  const root = createRoot(document.createElement("div"));
  const file = { id: "a", path: "a", modifiedAtMs: 1, sizeBytes: 24 } as AssetSummary;
  const stable = { ...file, id: "b", path: "b" };
  const render = (first: AssetSummary) => act(async () => root.render(
    <FilmstripPreviewPreloader assets={[first, stable]} />,
  ));
  try {
    await render(file);
    const changed = { ...file, sizeBytes: 25 };
    await render(changed);
    const signals = preload.mock.calls.map(call => (call as unknown as [AssetSummary, number, AbortSignal])[2]);
    expect(signals.map(signal => signal.aborted)).toEqual([true, false, false]);
    expect(preload).toHaveBeenLastCalledWith(changed, 0, signals[2]);
  } finally {
    await act(async () => root.unmount());
    vi.unstubAllGlobals();
  }
});
