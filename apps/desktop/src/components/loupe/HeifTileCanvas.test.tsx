// @vitest-environment jsdom
import { act, StrictMode } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { clearBrowserImageResources, isBrowserImageReady, markBrowserImageReady, protectBrowserImages } from "@/lib/cache/browserImageCache";
import { heifDisplayKey } from "@/lib/preview/preview";
import { retainFolderThumbnail } from "@/lib/cache/folderThumbnailCache";
import { HeifTileCanvas } from "./HeifTileCanvas";

const mocks = vi.hoisted(() => ({
  start: vi.fn(), cancel: vi.fn(), renew: vi.fn(), release: vi.fn(),
  listen: vi.fn(), mark: vi.fn(), perfActive: vi.fn(() => true),
}));
vi.mock("@/lib/api", () => ({
  isTauri: () => true,
  startHeifFull: mocks.start,
  cancelHeifDecode: mocks.cancel,
  renewMediaResource: mocks.renew,
  releaseMediaResource: mocks.release,
  heifTileUrl: (url: string) => url,
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: mocks.listen }));
vi.mock("@/lib/diagnostics/perfProbe", () => ({ perfMark: mocks.mark, isPerfActive: mocks.perfActive }));

const asset: AssetSummary = {
  id: "hif", path: "/photos/a.hif", name: "a.hif", extension: "hif",
  kind: "heif", sizeBytes: 100, modifiedAtMs: 1, hasSidecar: false,
};
const artifact = {
  delivery: "artifact", result: {
    path: "/cache/full.jpg", url: "oxy-media://localhost/resource/full",
    width: 6000, height: 4000, kind: "decoded", renderLevel: "full",
    resource: { resourceId: "full", url: "oxy-media://localhost/resource/full", mediaType: "image/jpeg" },
  },
};
let root: Root;
let container: HTMLDivElement;
const artifactDisplayed = vi.fn();
const presentationReady = vi.fn();
const imageSize = vi.fn();
const status = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  mocks.perfActive.mockReturnValue(true);
  mocks.renew.mockResolvedValue(true);
  mocks.release.mockResolvedValue(undefined);
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("__OXY_DEBUG__", false);
  // Never deliver animation frames: an occluded WKWebView can suspend them.
  vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
  vi.stubGlobal("cancelAnimationFrame", vi.fn());
  mocks.listen.mockResolvedValue(vi.fn());
  mocks.start.mockResolvedValue({ delivery: "tiles", session: {
    id: "session", width: 6000, height: 4000, tileSize: 512,
    expectedTiles: 96, status: "decoding",
  } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  clearBrowserImageResources();
  await Promise.resolve();
  container.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

async function render(selected = asset, displaySharpening = true, previewDisplaySize?: { width: number; height: number },
  priority: "loupe" | "preload" = "loupe") {
  await act(async () => root.render(
    <StrictMode><HeifTileCanvas asset={selected} displaySharpening={displaySharpening}
      previewDisplaySize={previewDisplaySize} priority={priority}
      onArtifactDisplayed={artifactDisplayed}
      onPresentationReady={presentationReady}
      onImageSize={imageSize} onStatus={status} /></StrictMode>,
  ));
}

describe("HEIF speculative Full budget", () => {
  const preload = () => render(asset, true, undefined, "preload");
  const key = heifDisplayKey(asset, true);
  function protectCurrent(height = 8192) {
    protectBrowserImages(["current"]);
    markBrowserImageReady("current", { width: 16384, height });
  }

  it("uses a memory hit without moving the mounted image or renewing it", async () => {
    const host = document.createElement("div");
    const image = document.createElement("img");
    host.appendChild(image);
    protectBrowserImages([key]);
    markBrowserImageReady(key, { width: 16384, height: 8192 }, image, "full");
    await preload();
    expect(image.parentElement).toBe(host);
    expect(presentationReady).toHaveBeenCalledOnce();
    expect(mocks.start).not.toHaveBeenCalled();
    expect(mocks.renew).not.toHaveBeenCalled();
  });

  it("skips IPC if no protected space remains but still loads a selected photo", async () => {
    protectCurrent();
    await preload();
    expect(mocks.listen).not.toHaveBeenCalled();
    expect(mocks.start).not.toHaveBeenCalled();
    expect(status).toHaveBeenCalledExactlyOnceWith("cancelled");
    await render();
    expect(mocks.start).toHaveBeenCalledOnce();
    expect(container.querySelector("canvas")?.width).toBe(6000);
  });

  it("can still withdraw after installing listeners but before starting native work", async () => {
    const stop = vi.fn();
    mocks.listen.mockResolvedValueOnce(stop).mockImplementationOnce(async () => {
      protectCurrent();
      return stop;
    });
    await preload();
    expect(stop).toHaveBeenCalledTimes(2);
    expect(mocks.start).not.toHaveBeenCalled();
    expect(status).toHaveBeenCalledExactlyOnceWith("cancelled");
  });

  it("uses the matching thumbnail's display extent before IPC and ignores it after replacement", async () => {
    protectCurrent(8191);
    const image = document.createElement("img");
    Object.defineProperties(image, { naturalWidth: { value: 160 }, naturalHeight: { value: 120 } });
    const displaySize = { width: 9504, height: 6336 };
    vi.stubGlobal("URL", { revokeObjectURL: vi.fn() });
    await retainFolderThumbnail(asset, image, {
      displaySize, contentRect: { x: 0, y: 7, width: 160, height: 106 },
    }, undefined, new Blob());
    await preload();
    expect(mocks.listen).not.toHaveBeenCalled();
    expect(mocks.start).not.toHaveBeenCalled();
    expect(mocks.mark).toHaveBeenCalledWith("heif:preload-budget", { assetName: asset.name, ...displaySize });
    await render({ ...asset, sizeBytes: asset.sizeBytes + 1 }, true, undefined, "preload");
    expect(mocks.start).toHaveBeenCalledOnce();
  });

  it.each(["artifact", "tiles"])("declines a large %s reply before reading pixels", async delivery => {
    protectCurrent(8191);
    const stop = vi.fn();
    mocks.listen.mockResolvedValue(stop);
    if (delivery === "artifact") mocks.start.mockResolvedValueOnce(artifact);
    await preload();
    expect(mocks.start).toHaveBeenCalledOnce();
    expect(stop).toHaveBeenCalledTimes(2);
    expect(status).toHaveBeenCalledExactlyOnceWith("cancelled");
    expect(presentationReady).not.toHaveBeenCalled();
    expect(container.querySelector("img")).toBeNull();
    expect(mocks.renew).not.toHaveBeenCalled();
    expect(container.querySelector("canvas")?.width).not.toBe(6000);
    await act(async () => root.render(null));
    if (delivery === "artifact") expect(mocks.release).toHaveBeenCalledExactlyOnceWith("full");
    else expect(mocks.cancel).toHaveBeenCalledExactlyOnceWith("session");
  });

  it("rechecks the decoded JPEG dimensions and returns its lease on a late budget change", async () => {
    mocks.start.mockResolvedValueOnce(artifact);
    await preload();
    const image = container.querySelector("img")!;
    Object.defineProperties(image, { naturalWidth: { value: 6000 }, naturalHeight: { value: 4000 } });
    expect(mocks.renew).toHaveBeenCalledWith("full");
    protectCurrent();
    await act(async () => image.dispatchEvent(new Event("load")));
    expect(status).toHaveBeenCalledExactlyOnceWith("cancelled");
    expect(mocks.release).toHaveBeenCalledExactlyOnceWith("full");
    expect(container.querySelector("img")).toBeNull();
    expect(isBrowserImageReady(key)).toBe(false);
    expect(presentationReady).not.toHaveBeenCalled();
  });

  it("keeps a fitting neighbor leased and ready for the foreground", async () => {
    protectCurrent(6000);
    mocks.start.mockResolvedValueOnce(artifact);
    // LoupePredecoder advances in the load callback, in the same commit
    // that would otherwise remove the pending image's hidden style.
    presentationReady.mockImplementationOnce(() => root.render(null));
    await preload();
    const image = container.querySelector("img")!;
    Object.defineProperties(image, { naturalWidth: { value: 6000 }, naturalHeight: { value: 4000 } });
    await act(async () => image.dispatchEvent(new Event("load")));
    expect(presentationReady).toHaveBeenCalledOnce();
    expect(container.contains(image)).toBe(false);
    expect(isBrowserImageReady("current")).toBe(true);
    expect(isBrowserImageReady(key)).toBe(true);
    expect(mocks.release).not.toHaveBeenCalledWith("full");
    await render();
    expect(container.contains(image)).toBe(true);
    expect(getComputedStyle(image).visibility).toBe("visible");
    expect(mocks.start).toHaveBeenCalledOnce();
  });

  it("drops the finished tile canvas if the protected set grows before its paint frame", async () => {
    mocks.start.mockResolvedValueOnce({ delivery: "tiles", session: {
      id: "session", width: 512, height: 512, tileSize: 512, expectedTiles: 1, status: "decoding",
    } });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ putImageData: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("ImageData", class {});
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue(new Response(new Uint8Array(512 * 512 * 4))));
    await preload();
    const identity = { sessionId: "session", generation: mocks.start.mock.lastCall![1] };
    const tile = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    const update = mocks.listen.mock.calls.find(([name]) => name === "heif-decode-status")![1];
    await act(async () => tile({ payload: {
      ...identity, url: "tile", payload: "rgba", x: 0, y: 0, width: 512, height: 512,
    } }));
    await act(async () => update({ payload: { ...identity, status: "complete" } }));
    protectCurrent();
    const paint = vi.mocked(requestAnimationFrame).mock.lastCall![0];
    await act(async () => paint(0));
    expect(status).toHaveBeenLastCalledWith("cancelled");
    expect(mocks.cancel).toHaveBeenCalledExactlyOnceWith("session");
    expect(isBrowserImageReady(key)).toBe(false);
    expect(presentationReady).not.toHaveBeenCalled();
  });
});

describe("HEIF full presentation lifecycle", () => {
  it("keeps the upright extent when the two HIF rasters have different rounded aspects", async () => {
    const displaySize = { width: 4672, height: 7008 };
    mocks.start.mockResolvedValue({ delivery: "tiles", session: {
      id: "session", ...displaySize, tileSize: 512, expectedTiles: 140, status: "decoding",
    } });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ putImageData: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("ImageData", class {});
    const fetchFrame = vi.fn();
    vi.stubGlobal("fetch", fetchFrame);
    await render(asset, true, displaySize);
    const { receive } = mocks.start.mock.calls[0][5];
    for (const [width, height] of [[107, 160], [1080, 1616]]) {
      fetchFrame.mockResolvedValueOnce({ ok: true, arrayBuffer: async () => new ArrayBuffer(width * height * 4) });
      await act(async () => receive({ resource: { resourceId: String(width), url: "base" }, width, height, displaySize }));
      expect(container.querySelector("canvas")?.width).toBe(width);
    }
    expect(imageSize).toHaveBeenCalledExactlyOnceWith(displaySize);
    expect(mocks.mark).toHaveBeenCalledWith("heif:base-painted", expect.objectContaining({
      generation: mocks.start.mock.calls[0][1], width: 1080, height: 1616,
    }));
    await act(async () => receive({
      resource: { resourceId: "wrong", url: "wrong" }, width: 1120, height: 1664,
      displaySize: { width: 7008, height: 4672 },
    }));
    expect(fetchFrame).toHaveBeenCalledTimes(2);
    expect(mocks.release).toHaveBeenCalledWith("wrong");
    expect(container.querySelector("canvas")?.width).toBe(1080);
    fetchFrame.mockResolvedValueOnce({ ok: true, arrayBuffer: async () => new ArrayBuffer(512 * 512 * 4) });
    const tileListener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    await act(async () => tileListener({ payload: {
      sessionId: "session", generation: mocks.start.mock.lastCall![1],
      url: "tile-0", payload: "rgba", x: 0, y: 0, width: 512, height: 512,
    } }));
    // A matching native base already covers the late thumbnail.
    await render(asset, true, { width: 7008, height: 4672 });
    expect(container.querySelectorAll("canvas")[1].style.visibility).toBe("visible");
    expect(imageSize.mock.calls).toEqual([[displaySize], [displaySize]]);
  });

  it("upgrades a base once and releases slower, stale and superseded WebView frames", async () => {
    const putImageData = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ putImageData } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("ImageData", class {});
    let finish!: (buffer: ArrayBuffer) => void;
    vi.stubGlobal("fetch", vi.fn()
      .mockResolvedValueOnce({ ok: true, arrayBuffer: () => new Promise<ArrayBuffer>((resolve) => { finish = resolve; }) })
      .mockResolvedValueOnce({ ok: true, arrayBuffer: async () => new ArrayBuffer(4 * 8 * 4) }));
    await render();
    const { receive, hasThumbnail } = mocks.start.mock.calls[0][5];
    expect(hasThumbnail).toBe(false);
    const frame = (key: string, width: number) => ({
      resource: { resourceId: key, url: key }, width, height: 4, displaySize: { width: 6000, height: 4000 },
    });
    const slow = receive(frame("small", 2));
    await Promise.resolve();
    await act(async () => receive(frame("medium", 8)));
    finish(new ArrayBuffer(4 * 2 * 4));
    await slow;
    expect(putImageData).toHaveBeenCalledTimes(1);
    expect(container.querySelector("canvas")?.width).toBe(8);
    expect(imageSize).toHaveBeenCalledWith({ width: 6000, height: 4000 });
    await render({ ...asset, id: "next", path: "/photos/b.hif" });
    await receive(frame("late", 16));
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(putImageData).toHaveBeenCalledTimes(1);
    for (const key of ["small", "medium", "late"]) expect(mocks.release).toHaveBeenCalledWith(key);
  });

  it("keeps full detail when a base arrives after the cached JPEG loads", async () => {
    mocks.start.mockResolvedValue(artifact);
    const fetchBase = vi.fn();
    vi.stubGlobal("fetch", fetchBase);
    await render();
    await act(async () => { container.querySelector("img")!.dispatchEvent(new Event("load")); });
    await mocks.start.mock.calls[0][5].receive({
      resource: { resourceId: "late", url: "late" }, width: 1, height: 1,
    });
    expect(fetchBase).not.toHaveBeenCalled();
    expect(mocks.release).toHaveBeenCalledWith("late");
    expect(container.querySelector("img")?.src).toContain("/full");
  });

  it("commits the first tile visibility before scheduling its paint frame", async () => {
    mocks.start.mockResolvedValue({ delivery: "tiles", session: {
      id: "session", width: 1024, height: 512, tileSize: 512,
      expectedTiles: 2, status: "decoding",
    } });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => new Blob(["jpeg"]) }));
    vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValue({ close: vi.fn() }));
    await render(asset, true, { width: 1024, height: 512 });
    const visibilityAtFrameRequest: string[] = [];
    vi.mocked(requestAnimationFrame).mockImplementation(() => {
      visibilityAtFrameRequest.push(container.querySelector("canvas")!.style.visibility);
      return 1;
    });
    const tileListener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    await act(async () => tileListener({ payload: {
      sessionId: "session", generation: mocks.start.mock.lastCall![1],
      url: "tile-0", payload: "jpeg", x: 0, y: 0, width: 512, height: 512,
    } }));
    // No second tile or completion event has arrived, and no frame was run.
    expect(visibilityAtFrameRequest).toEqual(["visible"]);
    expect(imageSize).toHaveBeenCalledWith({ width: 1024, height: 512 });
    await act(async () => vi.mocked(requestAnimationFrame).mock.lastCall![0](0));
    expect(mocks.mark).toHaveBeenCalledWith("heif:first-tile-painted", expect.objectContaining({
      generation: mocks.start.mock.lastCall![1], drawn: 1,
    }));
  });

  it.each(["empty", "missing", "failed"])("keeps the base when the final tile set is %s", async (scenario) => {
    const displaySize = { width: 1024, height: 512 };
    mocks.start.mockResolvedValue({ delivery: "tiles", session: {
      id: "session", ...displaySize, tileSize: 512, expectedTiles: 2, status: "decoding",
    } });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ putImageData: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("ImageData", class {});
    const fetchFrame = vi.fn().mockResolvedValueOnce(new Response(new Uint8Array(2 * 1 * 4)));
    if (scenario === "failed") fetchFrame.mockResolvedValueOnce(new Response(null, { status: 404 }));
    fetchFrame.mockResolvedValueOnce(new Response(new Uint8Array(512 * 512 * 4)));
    vi.stubGlobal("fetch", fetchFrame);
    await render();
    const { receive } = mocks.start.mock.calls[0][5];
    await act(async () => receive({
      resource: { resourceId: "base", url: "base" }, width: 2, height: 1, displaySize,
    }));
    const [base, canvas] = container.querySelectorAll("canvas");
    const identity = { sessionId: "session", generation: mocks.start.mock.lastCall![1] };
    const tileListener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    const statusListener = mocks.listen.mock.calls.find(([name]) => name === "heif-decode-status")![1];
    const xs = scenario === "empty" ? [] : scenario === "missing" ? [0] : [0, 512];
    for (const x of xs) {
      await act(async () => tileListener({ payload: {
        ...identity, url: "tile", payload: "rgba", x, y: 0, width: 512, height: 512,
      } }));
    }
    await act(async () => statusListener({ payload: { ...identity, status: "complete" } }));
    await act(async () => vi.mocked(requestAnimationFrame).mock.lastCall?.[0](0));
    expect(status.mock.calls.map(([value]) => value)).toEqual(["decoding", "failed"]);
    expect(presentationReady).not.toHaveBeenCalled();
    expect(isBrowserImageReady(heifDisplayKey(asset, true))).toBe(false);
    expect(container.contains(base)).toBe(true);
    expect(canvas.style.visibility).toBe("hidden");
    expect(mocks.mark.mock.calls.map(([name]) => name)).not.toContain("heif:all-tiles-painted");
    const { generation } = identity;
    expect(mocks.mark).toHaveBeenCalledWith("heif:incomplete-tiles", expect.objectContaining({ generation }));
    if (scenario === "failed") {
      expect(mocks.mark).toHaveBeenCalledWith("heif:first-tile-ready", expect.objectContaining({ generation, x: 0 }));
      expect(mocks.mark).toHaveBeenCalledWith("heif:tile-error", expect.objectContaining({ generation, x: 0 }));
      expect(mocks.mark).toHaveBeenCalledWith("heif:first-tile-drawn", expect.objectContaining({ generation, x: 512 }));
    }
  });

  it.each([false, true])("holds conflicting geometry until Full replaces the preview (late preview: %s)", async late => {
    mocks.start.mockResolvedValue({ delivery: "tiles", session: {
      id: "session", width: 1024, height: 512, tileSize: 512,
      expectedTiles: 2, status: "decoding",
    } });
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => new Blob(["jpeg"]) }));
    let finish!: (value: { close: () => void }) => void;
    vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValueOnce({ close: vi.fn() })
      .mockReturnValueOnce(new Promise((resolve) => { finish = resolve; })));
    const preview = { width: 4672, height: 7008 };
    const full = { width: 1024, height: 512 };
    await render(asset, true, late ? undefined : preview);
    const generation = mocks.start.mock.lastCall![1];
    const tileListener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    const statusListener = mocks.listen.mock.calls.find(([name]) => name === "heif-decode-status")![1];
    for (const x of [0, 512]) {
      await act(async () => tileListener({ payload: {
        sessionId: "session", generation, url: `tile-${x}`, payload: "jpeg", x, y: 0, width: 512, height: 512,
      } }));
      if (late && x === 0) {
        expect(container.querySelector("canvas")?.style.visibility).toBe("visible");
        await render(asset, true, full);
        expect(container.querySelector("canvas")?.style.visibility).toBe("visible");
        expect(imageSize).toHaveBeenCalledExactlyOnceWith(full);
        await render(asset, true, preview);
        expect(mocks.start).toHaveBeenCalledOnce();
      }
      expect(imageSize.mock.calls).toEqual(late ? [[full], [preview]] : []);
      expect(container.querySelector("canvas")?.style.visibility).toBe("hidden");
    }
    await act(async () => statusListener({ payload: { sessionId: "session", generation, status: "complete" } }));
    expect(status.mock.calls.map(([value]) => value)).toEqual(["decoding"]);
    expect(presentationReady).not.toHaveBeenCalled();
    await act(async () => finish({ close: vi.fn() }));
    const paint = vi.mocked(requestAnimationFrame).mock.lastCall![0];
    await act(async () => paint(0));
    expect(imageSize).toHaveBeenLastCalledWith(full);
    expect(container.querySelector("canvas")?.style.visibility).toBe("visible");
    const calls = vi.mocked(requestAnimationFrame).mock.calls.length;
    for (const late of ["complete", "cancelled", "failed"]) {
      await act(async () => statusListener({ payload: { sessionId: "session", generation, status: late } }));
    }
    await act(async () => tileListener({ payload: {
      sessionId: "session", generation, url: "late", payload: "jpeg", x: 1, y: 0, width: 512, height: 512,
    } }));
    expect(fetch).toHaveBeenCalledTimes(2);
    expect(requestAnimationFrame).toHaveBeenCalledTimes(calls);
    expect(presentationReady).toHaveBeenCalledTimes(1);
    expect(status.mock.calls.map(([value]) => value)).toEqual(["decoding", "complete"]);
    expect(container.querySelector("canvas")?.style.visibility).toBe("visible");
    await act(async () => root.render(null));
    expect(mocks.mark.mock.calls.map(([name, detail]) => [name, detail.generation])).toEqual([
      ["heif:listen-start", generation],
      ["heif:session-ready", generation],
      ["heif:first-tile-ready", generation],
      ["heif:first-tile-drawn", generation],
      ["heif:backend-complete", generation],
      ["heif:all-tiles-painted", generation],
      ["heif:cleanup", generation],
    ]);
  });

  it("keeps a restored displayed artifact leased when the UI cache is cleared", async () => {
    const image = document.createElement("img");
    markBrowserImageReady(heifDisplayKey(asset, true), { width: 600, height: 400 }, image, "full");
    await render();
    expect(container.contains(image)).toBe(true);
    expect(mocks.renew).toHaveBeenCalledWith("full");
    await act(async () => clearBrowserImageResources());
    expect(mocks.release).not.toHaveBeenCalledWith("full");
    await act(async () => root.render(null));
    expect(mocks.release).toHaveBeenCalledWith("full");
  });

  it("restores completed pixels without another native decode on return", async () => {
    const snapshot = document.createElement("canvas");
    snapshot.width = 600; snapshot.height = 400;
    markBrowserImageReady(heifDisplayKey(asset, true), { width: 600, height: 400 }, snapshot);
    const drawImage = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);
    await render();
    expect(mocks.start).not.toHaveBeenCalled();
    expect(drawImage).not.toHaveBeenCalled();
    expect(container.contains(snapshot)).toBe(true);
    expect(status).toHaveBeenCalledWith("complete");
  });

  it("never restores a completed artifact for a same-timestamp replacement", async () => {
    mocks.start.mockResolvedValueOnce(artifact);
    await render();
    const image = container.querySelector("img")!;
    await act(async () => image.dispatchEvent(new Event("load")));
    await act(async () => root.render(null));
    mocks.start.mockClear();
    await render({ ...asset, sizeBytes: asset.sizeBytes + 1 });
    expect(container.contains(image)).toBe(false);
    expect(mocks.start).toHaveBeenCalledOnce();
  });

  it("displays the matching full artifact directly and requeries when sharpening changes", async () => {
    mocks.start.mockResolvedValue(artifact);
    const context = vi.spyOn(HTMLCanvasElement.prototype, "getContext");
    await render(asset, true);
    expect(mocks.start.mock.lastCall?.[2]).toBe(true);
    const pending = container.querySelector("img")!;
    expect(pending.src).toBe(artifact.result.url);
    expect(imageSize).not.toHaveBeenCalled();
    await act(async () => pending.dispatchEvent(new Event("load")));
    expect(container.querySelector("img")?.style.visibility).not.toBe("hidden");
    expect(imageSize).toHaveBeenCalledWith({ width: 6000, height: 4000 });
    expect(context).not.toHaveBeenCalled();
    const plain = { ...artifact, result: {
      ...artifact.result, url: "oxy-media://localhost/resource/plain",
      resource: { ...artifact.result.resource, resourceId: "plain", url: "oxy-media://localhost/resource/plain" },
    } };
    mocks.start.mockResolvedValue(plain);
    await render(asset, false);
    expect(mocks.start.mock.lastCall?.[2]).toBe(false);
    expect([...container.querySelectorAll("img")].map((image) => image.src)).not.toContain(artifact.result.url);
    expect(container.querySelector("img")?.src).toBe(plain.result.url);
    expect(context).not.toHaveBeenCalled();
  });

  it("does not draw a late bitmap onto the next selection and always closes it", async () => {
    const drawImage = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);
    const fetchTile = vi.fn().mockResolvedValue({ ok: true, blob: async () => new Blob(["jpeg"]) });
    vi.stubGlobal("fetch", fetchTile);
    let complete!: (bitmap: ImageBitmap) => void;
    const bitmap = { close: vi.fn() } as unknown as ImageBitmap;
    vi.stubGlobal("createImageBitmap", vi.fn(() => new Promise<ImageBitmap>((resolve) => { complete = resolve; })));
    await render();
    const listener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    await act(async () => listener({ payload: {
      sessionId: "session", generation: mocks.start.mock.calls[0][1],
      url: "tile", payload: "jpeg", x: 0, y: 0, width: 512, height: 512,
    } }));
    expect(createImageBitmap).toHaveBeenCalledTimes(1);
    await render({ ...asset, id: "next", path: "/photos/b.hif", name: "b.hif" });
    await act(async () => complete(bitmap));
    expect(drawImage).not.toHaveBeenCalled();
    expect(bitmap.close).toHaveBeenCalledTimes(1);
    expect(fetchTile.mock.calls[0][1].signal.aborted).toBe(true);
  });

  it.each(["failed", "cancelled"])("drops partial, in-flight, queued and late tiles when %s", async (terminal) => {
    const drawImage = vi.fn();
    vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);
    const response = { ok: true, blob: vi.fn(async () => new Blob(["jpeg"])) };
    let resolveFetch!: (value: typeof response) => void;
    const delayed = new Promise<typeof response>((resolve) => { resolveFetch = resolve; });
    const fetchTile = vi.fn().mockResolvedValueOnce(response).mockResolvedValueOnce(response)
      .mockReturnValue(delayed);
    vi.stubGlobal("fetch", fetchTile);
    let resolvePending!: (value: ImageBitmap) => void;
    const pending = { close: vi.fn() } as unknown as ImageBitmap;
    vi.stubGlobal("createImageBitmap", vi.fn()
      .mockResolvedValueOnce({ close: vi.fn() })
      .mockImplementationOnce(() => new Promise<ImageBitmap>((resolve) => { resolvePending = resolve; })));
    await render();
    const generation = mocks.start.mock.lastCall![1];
    const tileListener = mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1];
    const statusListener = mocks.listen.mock.calls.find(([name]) => name === "heif-decode-status")![1];
    const tile = (x: number) => ({ payload: {
      sessionId: "session", generation, url: `tile-${x}`, payload: "jpeg", x, y: 0, width: 512, height: 512,
    } });
    await act(async () => tileListener(tile(0)));
    expect(container.querySelector("canvas")?.style.visibility).toBe("visible");
    await act(async () => {
      for (let x = 512; x <= 5 * 512; x += 512) tileListener(tile(x));
    });
    expect(fetchTile).toHaveBeenCalledTimes(5); // First tile drawn, four active, one queued.
    await act(async () => statusListener({ payload: {
      sessionId: "session", generation, status: terminal,
    } }));
    await act(async () => resolveFetch(response));
    await act(async () => resolvePending(pending));
    await act(async () => tileListener(tile(6 * 512)));
    await act(async () => statusListener({ payload: { sessionId: "session", generation, status: "complete" } }));
    const scheduledPaint = vi.mocked(requestAnimationFrame).mock.lastCall![0];
    await act(async () => scheduledPaint(0));
    expect(fetchTile).toHaveBeenCalledTimes(5);
    expect(response.blob).toHaveBeenCalledTimes(2);
    expect(status).toHaveBeenLastCalledWith(terminal, undefined);
    expect(mocks.mark).toHaveBeenCalledWith(`heif:backend-${terminal}`, expect.objectContaining({ generation }));
    expect(fetchTile.mock.calls[1][1].signal.aborted).toBe(true);
    expect(drawImage).toHaveBeenCalledTimes(1);
    expect(pending.close).toHaveBeenCalledTimes(1);
    expect(mocks.mark.mock.calls.map(([name]) => name)).not.toContain("heif:all-tiles-painted");
    expect(mocks.mark.mock.calls.map(([name]) => name)).not.toContain("heif:first-tile-painted");
    expect(container.querySelector("canvas")?.style.visibility).toBe("hidden");
  });

  it("skips buffered tiles but keeps the independent base if cancellation beats the session reply", async () => {
    const resize = vi.spyOn(HTMLCanvasElement.prototype, "width", "set");
    vi.stubGlobal("fetch", vi.fn());
    mocks.start.mockImplementationOnce(async (_, generation) => {
      const sessionId = "cancelled-session";
      const event = { generation, sessionId };
      mocks.listen.mock.calls.find(([name]) => name === "heif-tile-ready")![1]({
        payload: { ...event, x: 0, y: 0, width: 512, height: 512, url: "tile", payload: "jpeg" },
      });
      mocks.listen.mock.calls.find(([name]) => name === "heif-decode-status")![1]({
        payload: { ...event, status: "cancelled" },
      });
      return { delivery: "tiles", session: {
        id: sessionId, width: 6000, height: 4000, tileSize: 512, status: "decoding",
      } };
    });
    await render();
    expect(status).toHaveBeenLastCalledWith("cancelled", undefined);
    expect(fetch).not.toHaveBeenCalled();
    expect(resize).not.toHaveBeenCalled();
    expect(mocks.mark.mock.calls).toEqual([
      ["heif:listen-start", expect.objectContaining({ generation: mocks.start.mock.calls[0][1] })],
      ["heif:backend-cancelled", expect.objectContaining({ generation: mocks.start.mock.calls[0][1] })],
    ]);
    vi.spyOn(HTMLCanvasElement.prototype, "getContext")
      .mockReturnValue({ putImageData: vi.fn() } as unknown as CanvasRenderingContext2D);
    vi.stubGlobal("ImageData", class {});
    vi.mocked(fetch).mockResolvedValueOnce(new Response(new Uint8Array(3 * 2 * 4)));
    await act(async () => mocks.start.mock.calls[0][5].receive({
      resource: { resourceId: "base", url: "base" }, width: 3, height: 2,
      displaySize: { width: 6000, height: 4000 },
    }));
    expect(container.querySelector("canvas")?.width).toBe(3);
    expect(mocks.release).toHaveBeenCalledWith("base");
  });

  it("ignores a disposed session's late startup failure", async () => {
    let reject!: (error: Error) => void;
    mocks.start.mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
    await render();
    await render({ ...asset, id: "next", path: "/photos/b.hif", name: "b.hif" });
    status.mockClear();
    await act(async () => reject(new Error("old session failed")));
    expect(status).not.toHaveBeenCalled();
  });

  it("starts once in StrictMode without waiting for a paint frame", async () => {
    await render();
    expect(mocks.listen).toHaveBeenCalledTimes(2);
    expect(mocks.start).toHaveBeenCalledTimes(1);
    expect(imageSize).not.toHaveBeenCalled();
    const signal = mocks.start.mock.calls[0][3] as AbortSignal;
    expect(signal.aborted).toBe(false);
    await act(async () => root.render(null));
    expect(signal.aborted).toBe(true);
    expect(mocks.cancel).toHaveBeenCalledWith("session");
  });

  it("leases an artifact and records actual image loading before releasing it", async () => {
    mocks.start.mockResolvedValue(artifact);
    await render();
    expect(mocks.renew).toHaveBeenCalledWith("full");
    expect(artifactDisplayed).not.toHaveBeenCalled();
    expect(mocks.mark).not.toHaveBeenCalledWith("image:loaded", expect.anything());
    const generation = mocks.start.mock.calls[0][1];
    expect(mocks.mark).toHaveBeenCalledWith("heif:full-cache-hit", expect.objectContaining({ generation }));
    await act(async () => container.querySelector("img")!.dispatchEvent(new Event("load")));
    expect(mocks.mark).toHaveBeenCalledWith("image:loaded", expect.objectContaining({ stage: "full", generation }));
    expect(artifactDisplayed).toHaveBeenCalledTimes(1);
    await act(async () => root.render(null));
    expect(mocks.release).not.toHaveBeenCalledWith("full");
    await act(async () => clearBrowserImageResources());
    expect(mocks.release).toHaveBeenCalledWith("full");
  });

  it.each([false, true])("holds the displayed artifact until its replacement loads (replacement expires: %s)", async expires => {
    vi.useFakeTimers();
    try {
      mocks.start.mockResolvedValue(artifact);
      await render();
      await act(async () => container.querySelector("img")!.dispatchEvent(new Event("load")));
      const replacement = (resourceId: string) => {
        const url = `oxy-media://localhost/resource/${resourceId}`;
        return { ...artifact, result: { ...artifact.result, url,
          resource: { ...artifact.result.resource, resourceId, url } } };
      };
      if (expires) mocks.start.mockResolvedValueOnce(replacement("expired"));
      mocks.start.mockResolvedValue(replacement("fresh"));
      mocks.renew.mockImplementation((id: string) => Promise.resolve(id === "fresh"));
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      expect(mocks.start).toHaveBeenCalledTimes(expires ? 3 : 2);
      if (expires) expect(mocks.release).toHaveBeenCalledWith("expired");
      expect(container.querySelectorAll("img")).toHaveLength(2);
      expect(mocks.renew).toHaveBeenCalledWith("fresh");
      expect(mocks.release).not.toHaveBeenCalledWith("full");
      await act(async () => container.querySelector<HTMLImageElement>("img[src$='/fresh']")!.dispatchEvent(new Event("load")));
      expect(container.querySelectorAll("img")).toHaveLength(1);
      expect(mocks.release).toHaveBeenCalledWith("full");
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      expect(mocks.start).toHaveBeenCalledTimes(expires ? 3 : 2);
    } finally { vi.useRealTimers(); }
  });

  it("keeps the canvas available when an expired artifact recovers through tiles", async () => {
    vi.useFakeTimers();
    try {
      vi.stubGlobal("requestAnimationFrame", vi.fn(() => 1));
      mocks.perfActive.mockReturnValue(false);
      mocks.start.mockResolvedValue(artifact);
      await render();
      await act(async () => container.querySelector("img")!.dispatchEvent(new Event("load")));
      expect(container.querySelector("canvas")).not.toBeNull();
      mocks.start.mockResolvedValue({ delivery: "tiles", session: {
        id: "replacement", width: 512, height: 512, tileSize: 512,
        expectedTiles: 1, status: "decoding",
      } });
      mocks.renew.mockResolvedValue(false);
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      expect(container.querySelector("img")).not.toBeNull();
      const drawImage = vi.fn();
      vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage } as unknown as CanvasRenderingContext2D);
      vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => new Blob(["jpeg"]) }));
      vi.stubGlobal("createImageBitmap", vi.fn().mockResolvedValue({ close: vi.fn() }));
      const generation = mocks.start.mock.lastCall![1];
      const tileListener = mocks.listen.mock.calls.filter(([name]) => name === "heif-tile-ready").at(-1)![1];
      const statusListener = mocks.listen.mock.calls.filter(([name]) => name === "heif-decode-status").at(-1)![1];
      await act(async () => tileListener({ payload: {
        sessionId: "replacement", generation, url: "tile", payload: "jpeg",
        x: 0, y: 0, width: 512, height: 512,
      } }));
      expect(imageSize).toHaveBeenCalledExactlyOnceWith({ width: 6000, height: 4000 });
      expect(container.querySelector("canvas")?.style.visibility).toBe("hidden");
      await act(async () => statusListener({ payload: { sessionId: "replacement", generation, status: "complete" } }));
      const paint = vi.mocked(requestAnimationFrame).mock.lastCall![0];
      await act(async () => paint(0));
      expect(drawImage).toHaveBeenCalledTimes(1);
      expect(imageSize).toHaveBeenLastCalledWith({ width: 512, height: 512 });
      expect(container.querySelector("img")).toBeNull();
      expect(mocks.release).toHaveBeenCalledWith("full");
      expect(mocks.mark.mock.calls.some(([name]) => name.startsWith("heif:"))).toBe(false);
    } finally { vi.useRealTimers(); }
  });

  it("releases an artifact returned after unmount", async () => {
    let complete!: (value: typeof artifact) => void;
    mocks.start.mockReturnValue(new Promise((resolve) => { complete = resolve; }));
    await render();
    await act(async () => root.render(null));
    await act(async () => complete(artifact));
    expect(mocks.release).toHaveBeenCalledWith("full");
    expect(imageSize).not.toHaveBeenCalled();
  });

  it.each(["ready", "disposed", "failed"])("installs both listeners together and waits for both (%s)", async outcome => {
    let complete!: (value: () => void) => void;
    const stopTiles = vi.fn();
    const stopStatus = vi.fn();
    mocks.listen.mockReturnValueOnce(new Promise((resolve) => { complete = resolve; }));
    if (outcome === "failed") mocks.listen.mockRejectedValueOnce(new Error("missing status bridge"));
    else mocks.listen.mockResolvedValueOnce(stopStatus);
    await render();
    expect(mocks.listen.mock.calls.map(([name]) => name)).toEqual(["heif-tile-ready", "heif-decode-status"]);
    expect(mocks.start).not.toHaveBeenCalled();
    if (outcome === "disposed") {
      await act(async () => root.render(null));
      expect(stopStatus).toHaveBeenCalledTimes(1);
    }
    if (outcome === "failed") {
      expect(status).toHaveBeenCalledWith("failed");
      expect(mocks.mark).toHaveBeenCalledWith("heif:listen-failed", expect.objectContaining({ generation: expect.any(Number) }));
    }
    await act(async () => complete(stopTiles));
    expect(mocks.start).toHaveBeenCalledTimes(outcome === "ready" ? 1 : 0);
    expect(stopTiles).toHaveBeenCalledTimes(outcome === "ready" ? 0 : 1);
    await act(async () => root.render(null));
    expect(stopTiles).toHaveBeenCalledTimes(1);
    expect(stopStatus).toHaveBeenCalledTimes(outcome === "failed" ? 0 : 1);
  });
});
