// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { Thumbnail } from "@/components/browsing/Thumbnail";
import type { AssetSummary } from "@/types";
import {
  retainFolderThumbnail, clearFolderThumbnails, discardFolderThumbnail,
  getFolderThumbnail, getFolderThumbnailStats, joinFolderThumbnailLoad, preloadFolderThumbnail,
} from "./folderThumbnailCache";
import {
  BROWSER_IMAGE_RESOURCE_LIMITS, isBrowserImageReady, markBrowserImageReady, protectBrowserImages,
  setBrowserImageResourceScope,
} from "./browserImageCache";
import { retainMediaResource } from "./mediaResourceLease";
import { acceptImageProjection, clearImageProjections, getImageProjection, releasedFullPreload } from "@/lib/projection/imageProjection";
import { predecodeFullImage } from "@/lib/preview/fullPredecode";

const native = vi.hoisted(() => ({ request: vi.fn(), renew: vi.fn(), release: vi.fn() }));
vi.mock("@/lib/api", () => ({
  isTauri: () => true, previewUrl: () => undefined,
  generatedPreview: native.request, renewMediaResource: native.renew,
  releaseMediaResource: native.release,
}));
const createUrl = vi.fn();
const revokeUrl = vi.fn();
let serial = 0;

class DecodedImage {
  complete = true;
  crossOrigin = "";
  naturalWidth = 512;
  naturalHeight = 384;
  onload: (() => void) | null = null;
  onerror: (() => void) | null = null;
  value = "";
  set src(value: string) {
    this.value = value;
    if (value) queueMicrotask(() => this.onload?.());
  }
  get src() { return this.value; }
  decode() { return Promise.resolve(); }
}

const asset = (id: string, modifiedAtMs = 1) => ({
  id, path: `/photos/${id}.hif`, name: `${id}.hif`, extension: "hif",
  kind: "heif", sizeBytes: 1000, modifiedAtMs, hasSidecar: false,
} as AssetSummary);
function input(width = 512, height = 384) {
  const image = document.createElement("img");
  image.src = "https://media/thumbnail";
  Object.defineProperties(image, {
    naturalWidth: { value: width }, naturalHeight: { value: height },
  });
  return image;
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("__OXY_DEBUG__", false);
  vi.stubGlobal("Image", DecodedImage);
  vi.stubGlobal("URL", class extends URL {
    static createObjectURL = createUrl;
    static revokeObjectURL = revokeUrl;
  });
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => new Blob(["small-thumbnail"]) }));
  createUrl.mockImplementation(() => `blob:thumbnail-${serial++}`);
  revokeUrl.mockClear();
  native.request.mockClear();
  native.renew.mockReset().mockResolvedValue(false);
  native.release.mockReset().mockResolvedValue(undefined);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows");
  vi.spyOn(HTMLCanvasElement.prototype, "getContext").mockReturnValue({ drawImage: vi.fn() } as unknown as CanvasRenderingContext2D);
  vi.spyOn(HTMLCanvasElement.prototype, "toBlob").mockImplementation((callback) => callback(new Blob(["thumbnail"])));
  clearFolderThumbnails();
});
afterEach(() => {
  clearFolderThumbnails();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

it("retains the whole folder beyond both generic image-cache limits without native leases", async () => {
  const source = input();
  for (let index = 0; index < 1100; index++) await retainFolderThumbnail(asset(`${index}`), source);
  expect(getFolderThumbnailStats().count).toBe(1100);
  expect(getFolderThumbnailStats().decodedBytes).toBeGreaterThan(512 * 1024 * 1024);
  expect(getFolderThumbnail(asset("0"))?.image).toBeDefined();
  expect(getFolderThumbnail(asset("1099"))?.image).toBeDefined();
  expect(native.renew).not.toHaveBeenCalled();
  expect(native.release).not.toHaveBeenCalled();
});

it("retains small encoded thumbnails with one Blob URL and no canvas re-encoding", async () => {
  const blob = new Blob(["jpeg"], { type: "image/jpeg" });
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => blob }));
  createUrl.mockClear();
  await preloadFolderThumbnail(asset("encoded"), "https://media/thumbnail");
  const retained = getFolderThumbnail(asset("encoded"));
  expect(retained?.copiedFrom).toBe("https://media/thumbnail");
  expect(retained?.image.src).toBe(retained?.url);
  expect(retained?.width).toBe(512);
  expect(createUrl).toHaveBeenCalledExactlyOnceWith(blob);
  expect(HTMLCanvasElement.prototype.toBlob).not.toHaveBeenCalled();
  expect(revokeUrl).not.toHaveBeenCalled();
  clearFolderThumbnails();
  expect(revokeUrl).toHaveBeenCalledWith(retained?.url);
});

it("fences an encoded response that arrives after the folder changes", async () => {
  let finish!: (value: Blob) => void;
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: () => new Promise<Blob>((resolve) => { finish = resolve; }) }));
  const warming = preloadFolderThumbnail(asset("late-encoded"), "https://media/thumbnail");
  await Promise.resolve();
  const joined = joinFolderThumbnailLoad(asset("late-encoded"));
  clearFolderThumbnails();
  expect(joinFolderThumbnailLoad(asset("late-encoded"))).toBeUndefined();
  finish(new Blob(["jpeg"]));
  await expect(warming).rejects.toMatchObject({ name: "AbortError" });
  await expect(joined).rejects.toMatchObject({ name: "AbortError" });
  expect(getFolderThumbnail(asset("late-encoded"))).toBeUndefined();
});

it("preserves the native content rectangle and display geometry without conversion", async () => {
  const retained = await retainFolderThumbnail(asset("geometry"), input(), {
    displaySize: { width: 6000, height: 4000 },
    contentRect: { x: 128, y: 96, width: 256, height: 192 },
  });
  expect(retained).toMatchObject({ width: 512, height: 384, geometry: {
    displaySize: { width: 6000, height: 4000 },
    contentRect: { x: 128, y: 96, width: 256, height: 192 },
  } });
  expect(retained?.url).toMatch(/^blob:/);
  expect(HTMLCanvasElement.prototype.toBlob).not.toHaveBeenCalled();
});

it("rejects unbounded native output without synchronous canvas conversion", async () => {
  await expect(retainFolderThumbnail(asset("oversized"), input(6000, 4000))).rejects.toThrow("512-pixel");
  expect(HTMLCanvasElement.prototype.toBlob).not.toHaveBeenCalled();
  expect(getFolderThumbnail(asset("oversized"))).toBeUndefined();
});

it("shares visible and background fetches while preserving another consumer on abort", async () => {
  let finish!: (value: Blob) => void;
  const fetcher = vi.fn().mockResolvedValue({ ok: true, blob: () => new Promise<Blob>((resolve) => { finish = resolve; }) });
  vi.stubGlobal("fetch", fetcher);
  const controller = new AbortController();
  const first = preloadFolderThumbnail(asset("shared"), "https://media/a", undefined, controller.signal);
  const second = preloadFolderThumbnail(asset("shared"), "https://media/a");
  const joined = joinFolderThumbnailLoad(asset("shared"));
  expect(joined).toBeDefined();
  await Promise.resolve();
  controller.abort();
  await expect(first).rejects.toMatchObject({ name: "AbortError" });
  finish(new Blob(["jpeg"]));
  await Promise.all([second, joined]);
  expect(fetcher).toHaveBeenCalledTimes(1);
  expect(getFolderThumbnail(asset("shared"))).toBeDefined();
});

it.each(["ready", "failed", "unmounted", "discarded", "reset", "modified"])(
  "joins an in-flight folder copy when a thumbnail mounts (%s)", async state => {
    const file = asset("joining");
    let finish!: () => void;
    const pending = new Promise<Blob>((resolve, reject) => {
      finish = () => state === "failed" ? reject(new Error("read failed")) : resolve(new Blob(["jpeg"]));
    });
    vi.mocked(fetch).mockResolvedValueOnce({ ok: true, blob: () => pending } as Response);
    const resource = { resourceId: "joining", url: "oxy-media://localhost/resource/joining", mediaType: "image/jpeg" };
    acceptImageProjection({
      path: file.path, level: "thumbnail", sourceRevision: "first", validAt: 1, stateRevision: 1, status: "ready",
      result: { path: "", width: 512, height: 384, kind: "embedded", renderLevel: "thumbnail", resource },
    });
    native.renew.mockResolvedValue(true);
    const url = getImageProjection(file.path, "thumbnail")!.result!.url;
    const warming = preloadFolderThumbnail(file, url).catch(error => error.name);
    const client = new QueryClient();
    const container = document.createElement("div");
    const root = createRoot(container);
    const displayed = state === "modified" ? { ...file, sizeBytes: file.sizeBytes + 1 } : file;
    try {
      await act(async () => root.render(
        <QueryClientProvider client={client}><Thumbnail asset={displayed} /></QueryClientProvider>,
      ));
      expect(native.request).toHaveBeenCalledTimes(state === "modified" ? 1 : 0);
      if (state === "ready") expect(container.querySelector("img")?.getAttribute("src")).toBe(url);
      if (state === "unmounted") await act(async () => root.render(null));
      if (state === "discarded") discardFolderThumbnail(file.path);
      if (state === "reset") clearFolderThumbnails();
      await act(async () => {
        finish();
        await warming;
      });
      expect(fetch).toHaveBeenCalledOnce();
      expect(native.request).toHaveBeenCalledTimes(state === "failed" || state === "modified" ? 1 : 0);
      if (state === "ready") {
        expect(container.querySelector("img")?.getAttribute("src")).toBe(getFolderThumbnail(file)?.url);
        await act(async () => discardFolderThumbnail(file.path));
        expect(native.request).toHaveBeenCalledOnce();
      }
      if (state === "unmounted") expect(getFolderThumbnail(file)).toBeDefined();
      if (state === "discarded" || state === "reset") expect(getFolderThumbnail(file)).toBeUndefined();
    } finally {
      await act(async () => root.unmount());
      client.clear();
      clearImageProjections();
    }
  },
);

it("reuses the same decoded thumbnail across virtual mounts without re-requesting native media", async () => {
  const file = asset("cached");
  const retained = await retainFolderThumbnail(file, input(160, 120));
  const client = new QueryClient();
  const container = document.createElement("div");
  const mounted = createRoot(container);
  try {
    await act(async () => mounted.render(<QueryClientProvider client={client}><Thumbnail asset={file} /></QueryClientProvider>));
    expect(container.querySelector("img")?.getAttribute("src")).toBe(retained?.url);
    expect(container.querySelector(".thumbnail__fallback")).toBeNull();
    await act(async () => mounted.render(null));
    await act(async () => mounted.render(<QueryClientProvider client={client}><Thumbnail asset={file} /></QueryClientProvider>));
    expect(container.querySelector("img")?.getAttribute("src")).toBe(retained?.url);
    expect(native.request).not.toHaveBeenCalled();
    expect(native.renew).not.toHaveBeenCalled();
  } finally {
    await act(async () => mounted.unmount());
    client.clear();
  }
});

it("does not serve old pixels for a modified asset and revokes replaced Blob URLs", async () => {
  const before = await retainFolderThumbnail(asset("changed"), input());
  const modified = asset("changed", 2);
  expect(getFolderThumbnail(modified)).toBeUndefined();
  const after = await retainFolderThumbnail(modified, input());
  expect(getFolderThumbnail(modified)).toBe(after);
  expect(revokeUrl).toHaveBeenCalledWith(before?.url);
  discardFolderThumbnail(modified.path);
  expect(getFolderThumbnail(modified)).toBeUndefined();
  expect(revokeUrl).toHaveBeenCalledWith(after?.url);
});

it("discarding one asset does not cancel another asset's in-flight retention", async () => {
  let finish!: (value: Blob) => void;
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({
    ok: true,
    blob: () => new Promise<Blob>((resolve) => { finish = resolve; }),
  }));
  const warming = preloadFolderThumbnail(asset("warming"), "https://media/thumbnail");
  await Promise.resolve();

  discardFolderThumbnail(asset("deleted").path);
  finish(new Blob(["jpeg"]));
  await expect(warming).resolves.toBeUndefined();
  expect(getFolderThumbnail(asset("warming"))).toBeDefined();
});

it("keeps a mounted filmstrip copy while native Full replaces an expired descriptor", async () => {
  vi.stubGlobal("__TAURI_INTERNALS__", {});
  const file = { ...asset("filmstrip"), kind: "raw" as const, path: "/photos/photo.NEF", name: "photo.NEF", extension: "nef" };
  const retained = await retainFolderThumbnail(file, input(512, 339));
  const full = { path: file.path, level: "full", sourceRevision: "same", validAt: 1 } as const;
  const result = { path: "", width: 8256, height: 5504, kind: "embedded", renderLevel: "full", persistence: "pending" } as const;
  const resource = { resourceId: "old", url: "oxy-media://localhost/resource/old", mediaType: "image/jpeg" };
  acceptImageProjection({ ...full, status: "ready", stateRevision: 1, result: { ...result, resource } });
  const client = new QueryClient();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={file} /></QueryClientProvider>));
    const image = container.querySelector("img");
    expect(image?.getAttribute("src")).toBe(retained?.url);
    await act(async () => {
      acceptImageProjection({ ...full, validAt: 2, status: "loading", stateRevision: 2, result });
    });
    expect(getFolderThumbnail(file)).toBe(retained);
    expect(container.querySelector("img")).toBe(image);
    expect(native.request).not.toHaveBeenCalled();
    expect(revokeUrl).not.toHaveBeenCalled();
    await act(async () => {
      acceptImageProjection({ ...full, validAt: 3, status: "loading", stateRevision: 3, sourceRevision: "changed" });
    });
    expect(getFolderThumbnail(file)).toBeUndefined();
    expect(revokeUrl).toHaveBeenCalledWith(retained?.url);
    expect(native.request).toHaveBeenCalledOnce();
  } finally {
    await act(async () => root.unmount());
    client.clear();
    clearImageProjections();
  }
});

it("invalidates a folder copy when the browser replaces a mutable URL", async () => {
  const file = asset("mutable");
  const ready = { path: file.path, level: "thumbnail", status: "ready", sourceRevision: "same",
    result: { path: "/mutable.jpg", width: 512, height: 384, kind: "embedded", renderLevel: "thumbnail" } } as const;
  acceptImageProjection({ ...ready, validAt: 1, stateRevision: 1 });
  const retained = await retainFolderThumbnail(file, input());
  acceptImageProjection({ ...ready, validAt: 2, stateRevision: 2 });
  expect(getFolderThumbnail(file)).toBeUndefined();
  expect(revokeUrl).toHaveBeenCalledWith(retained?.url);
  clearImageProjections();
});

it.each(["jpeg", "raw"] as const)("uses only trusted Full dimensions before requesting a %s neighbor", async kind => {
  const file = { ...asset("large"), kind, path: `/photos/large.${kind}`, name: `large.${kind}`, extension: kind };
  const displaySize = { width: 8192, height: 6144 };
  await retainFolderThumbnail(file, input(), { displaySize, contentRect: { x: 0, y: 0, width: 512, height: 384 } });
  const result = { path: "/full", ...(kind === "jpeg" ? displaySize : { width: 512, height: 384 }),
    kind: kind === "jpeg" ? "original" : "embedded", renderLevel: "full",
    resource: { resourceId: "large", url: "https://media/large", mediaType: "image/jpeg" } } as const;
  const publish = () => {
    acceptImageProjection({ path: file.path, level: "full", status: "ready", sourceRevision: "one",
      validAt: 1, stateRevision: 1, result });
    const current = getImageProjection(file.path, "full")!;
    return { ...current.result, preloadSource: current };
  };
  native.request.mockImplementation(publish);
  native.renew.mockResolvedValue(true);
  markBrowserImageReady("selected", { width: 16384, height: 8192 });
  protectBrowserImages(["selected"]);
  try {
    await predecodeFullImage(file, new AbortController().signal);
    expect(native.request).not.toHaveBeenCalled();
    expect(native.renew).not.toHaveBeenCalled();
    expect(isBrowserImageReady("selected")).toBe(true);
    markBrowserImageReady("selected", { width: 12288, height: 8192 });
    await predecodeFullImage(file, new AbortController().signal);
    const skipped = kind === "jpeg";
    expect(native.request).toHaveBeenCalledTimes(skipped ? 0 : 1);
    expect(native.renew).toHaveBeenCalledTimes(skipped ? 0 : 1);
    expect(isBrowserImageReady("selected")).toBe(true);
    expect(isBrowserImageReady(result.resource.url)).toBe(!skipped);
    protectBrowserImages([]);
    await predecodeFullImage(file, new AbortController().signal);
    expect(native.request).toHaveBeenCalledTimes(1);
    expect(isBrowserImageReady(result.resource.url)).toBe(true);
  } finally {
    protectBrowserImages([]);
    clearImageProjections();
    native.request.mockReset();
  }
});

it.each(["retained", "persisted", "evicted", "pending-renewal", "stale-reply", "changed-during-decode", "new-summary"])(
  "checks a previously selected Full before preloading it as a neighbor (%s)", async state => {
    const file = { ...asset("selected"), kind: "raw" as const };
    const url = "https://media/selected";
    const result = { path: "/camera.jpg", width: 512, height: 384, renderLevel: "full", kind: "embedded",
      satisfaction: "satisfied", resource: { resourceId: "selected", url, mediaType: "image/jpeg" } } as const;
    const projection = { path: file.path, level: "full", status: "ready", sourceRevision: "one",
      validAt: 1, stateRevision: 1, result } as const;
    const newer = { ...projection, validAt: 2, stateRevision: 2 };
    // An event can precede the selected command reply, even with the same immutable URL.
    acceptImageProjection(state === "stale-reply" ? newer : projection);
    vi.stubGlobal("__TAURI_INTERNALS__", { invoke: vi.fn().mockResolvedValue(projection) });
    const { generatedPreview } = await vi.importActual<typeof import("@/lib/api")>("@/lib/api");
    native.request.mockImplementation(generatedPreview);
    native.renew.mockResolvedValue(true);
    if (state === "pending-renewal") native.renew.mockReturnValueOnce(new Promise(() => {}));
    const client = new QueryClient();
    const container = document.body.appendChild(document.createElement("div"));
    const root = createRoot(container);
    try {
      await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={file} large /></QueryClientProvider>));
      const image = container.querySelector<HTMLImageElement>(".thumbnail__pending-image")!;
      Object.defineProperties(image, { naturalWidth: { value: 512 }, naturalHeight: { value: 384 } });
      image.decode = async () => {
        if (state === "changed-during-decode") acceptImageProjection(newer);
      };
      await act(async () => { image.dispatchEvent(new Event("load")); });
      expect(isBrowserImageReady(url)).toBe(true);
      await act(async () => root.render(null));
      if (state === "persisted") acceptImageProjection({ ...projection, stateRevision: 2 });
      if (state === "evicted") {
        markBrowserImageReady("pressure", { width: 16384, height: 8192 });
        expect(isBrowserImageReady(url)).toBe(false);
        expect(releasedFullPreload(getImageProjection(file.path, "full"))).toBeUndefined();
        // Another reader reclaiming the same URL cannot restore the original group.
        markBrowserImageReady(url, result, input(), "selected");
      }
      const next = state === "new-summary" ? { ...file, modifiedAtMs: 2 } : file;
      await predecodeFullImage(next, new AbortController().signal);
      const calls = state === "retained" || state === "persisted" ? 1 : 2;
      expect(native.request).toHaveBeenCalledTimes(calls);
      // The preload command still returns validAt 1 after the mirror reached 2.
      const stale = state === "stale-reply" || state === "changed-during-decode";
      expect(native.renew).toHaveBeenCalledTimes(stale ? 1 : calls);
    } finally {
      await act(async () => root.unmount());
      container.remove();
      client.clear();
      clearImageProjections();
      native.request.mockReset();
    }
  },
);

function repeatedFull() {
  const file = { ...asset("repeat"), kind: "raw" as const };
  const url = "https://media/repeated";
  const result = { path: "/camera.jpg", width: 512, height: 384, renderLevel: "full", kind: "embedded",
    satisfaction: "satisfied", resource: { resourceId: "repeat", url, mediaType: "image/jpeg" } } as const;
  const projection = { path: file.path, level: "full", status: "ready", sourceRevision: "one",
    validAt: 1, stateRevision: 1, result } as const;
  acceptImageProjection(projection);
  native.request.mockImplementation(async () => ({
    ...result, url, preloadSource: getImageProjection(file.path, "full") ?? projection,
  }));
  native.renew.mockResolvedValue(true);
  return { file, url, result, projection };
}

it.each(["evicted", "failed", "cancelled", "skipped", "revision", "validity", "persisted-during-renewal", "persisted-during-decode"])(
  "only replaces a released Full lease after a successful, current preload (%s)", async state => {
    const { file, url, result, projection } = repeatedFull();
    const released = () => releasedFullPreload(getImageProjection(file.path, "full"));
    const preload = (controller = new AbortController()) => predecodeFullImage(file, controller.signal);
    await preload();
    markBrowserImageReady("pressure", { width: 16384, height: state === "skipped" ? 8191 : 8192 });
    expect(isBrowserImageReady(url)).toBe(false);
    expect(released()).toBe("repeat");

    // An unrelated reader can retain the new group even if this attempt fails.
    const release = state === "evicted" ? undefined : retainMediaResource("repeat");
    try {
      const controller = new AbortController();
      if (state === "skipped") protectBrowserImages(["pressure"]);
      if (state === "persisted-during-decode") {
        vi.spyOn(DecodedImage.prototype, "decode").mockImplementationOnce(async () => {
          acceptImageProjection({ ...projection, stateRevision: 2 });
        });
      }
      native.renew.mockImplementationOnce(async () => {
        if (state === "cancelled") controller.abort();
        if (state === "validity" || state === "revision" || state === "persisted-during-renewal") {
          acceptImageProjection({ ...projection, stateRevision: 2,
            validAt: state === "validity" ? 2 : 1, sourceRevision: state === "revision" ? "two" : "one" });
        }
        return state !== "failed";
      });
      if (state === "failed") await expect(preload(controller)).rejects.toThrow("expired");
      else if (state === "cancelled") await expect(preload(controller)).rejects.toMatchObject({ name: "AbortError" });
      else await preload(controller);
      const success = state === "evicted" || state.startsWith("persisted-");
      expect(isBrowserImageReady(url)).toBe(success);
      const afterAttempt = released();
      protectBrowserImages([]);
      if (!success) markBrowserImageReady(url, result, input(), "repeat");
      await preload();
      expect(native.request).toHaveBeenCalledTimes(success ? 2 : 3);
      expect(native.renew).toHaveBeenCalledTimes(success || state === "skipped" ? 2 : 3);
      expect(afterAttempt).toBe(success ? undefined : "repeat");
      expect(released()).toBeUndefined();
    } finally {
      protectBrowserImages([]);
      release?.();
      clearImageProjections();
      native.request.mockReset();
    }
  },
);

it.each(["retained", "size", "revision", "validity", "interim", "loading", "evicted", "cleared", "new-resource", "unpinned", "other-reader", "skipped", "changed-during-decode"])(
  "reuses a decoded Full neighbor only with the same live source (%s)", async state => {
    const { file, url, result, projection } = repeatedFull();
    const release = state === "other-reader" || state === "skipped" ? retainMediaResource("repeat") : undefined;
    try {
      if (state === "changed-during-decode") {
        vi.spyOn(DecodedImage.prototype, "decode").mockImplementationOnce(async () => {
          acceptImageProjection({ ...projection, validAt: 2, stateRevision: 2 });
        });
      }
      if (state === "skipped") {
        // Leave 64 KiB so the unknown RAW rendition reaches the post-request
        // size check, where its 512 × 384 pixels must be rejected.
        markBrowserImageReady("selected", { width: 16384, height: 8191 });
        protectBrowserImages(["selected"]);
      }
      await predecodeFullImage(file, new AbortController().signal);
      if (state === "skipped") {
        expect(isBrowserImageReady(url)).toBe(false);
        expect(native.renew).not.toHaveBeenCalled();
        // The same resident image needs no additional space even when it
        // and another protected entry fill the cache exactly.
        const remaining = BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes / 4 - result.width * result.height;
        markBrowserImageReady("selected", { width: 16384, height: remaining / 16384 });
        markBrowserImageReady(url, result, input(), "repeat");
        protectBrowserImages([url, "selected"]);
      }
      expect(isBrowserImageReady(url)).toBe(true);
      // Persistence can issue a newer mirror without changing the source.
      acceptImageProjection({ ...projection, stateRevision: 2,
        validAt: state === "validity" ? 2 : 1,
        sourceRevision: state === "revision" ? "two" : "one",
        status: state === "loading" ? "loading" : "ready",
        result: state === "interim" ? { ...result, satisfaction: "interim" } : result });
      if (state === "evicted") markBrowserImageReady("pressure", { width: 16384, height: 8192 });
      if (state === "cleared") clearImageProjections();
      if (state === "new-resource") markBrowserImageReady(url, result, input(), "different");
      if (state === "unpinned" || state === "other-reader") {
        for (let i = 0; i < BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases; i++) {
          markBrowserImageReady("pin-" + i, { width: 1, height: 1 }, undefined, "id-" + i);
        }
        expect(isBrowserImageReady(url)).toBe(true);
      }
      const next = state === "size" ? { ...file, sizeBytes: file.sizeBytes + 1 } : { ...file };
      await predecodeFullImage(next, new AbortController().signal);
      const calls = state === "retained" ? 1 : 2;
      if (state === "skipped") {
        // A resident interim URL still needs another allocation for its upgrade.
        acceptImageProjection({ ...projection, stateRevision: 3, status: "loading",
          result: { ...result, satisfaction: "interim" } });
        await predecodeFullImage(next, new AbortController().signal);
      }
      expect(native.request).toHaveBeenCalledTimes(calls);
      const invalid = state === "interim" || state === "loading" || state === "cleared";
      expect(native.renew).toHaveBeenCalledTimes(invalid || state === "skipped" ? 1 : calls);
    } finally {
      protectBrowserImages([]);
      release?.();
      clearImageProjections();
      native.request.mockReset();
    }
  },
);

it.each(["live", "expired", "replaced", "evicted", "shared", "retained"])("validates only the released neighbor URL during selection (%s)", async state => {
  const file = { ...asset("budget"), kind: "raw" as const };
  const retained = await retainFolderThumbnail(file, input());
  const size = { width: 8256, height: 5504 };
  const preloadFits = state === "evicted" || state === "shared" || state === "retained";
  if (!preloadFits) {
    protectBrowserImages(["current", "recent"]);
    markBrowserImageReady("current", size);
    markBrowserImageReady("recent", size);
  }
  const publish = (id: string, revision: number) => {
    acceptImageProjection({
      path: file.path, level: "full", status: "ready", sourceRevision: "one", stateRevision: revision, validAt: 1,
      result: { ...size, path: "/camera.jpg", kind: "embedded", renderLevel: "full",
        resource: { resourceId: id, url: "https://media/" + id, mediaType: "image/jpeg" } },
    });
    const current = getImageProjection(file.path, "full")!;
    return { ...current.result, preloadSource: current };
  };
  native.request.mockResolvedValueOnce(publish("neighbor", 1));
  native.renew.mockResolvedValue(true);
  await predecodeFullImage(file, new AbortController().signal);
  expect(isBrowserImageReady("https://media/neighbor")).toBe(preloadFits);
  expect(native.renew).toHaveBeenCalledTimes(preloadFits ? 1 : 0);
  const otherReader = state === "shared" ? retainMediaResource("neighbor") : undefined;
  if (state === "evicted" || state === "shared") {
    publish("neighbor", 2); // Persistence before eviction must keep the same lease history.
    markBrowserImageReady("current", { width: 16384, height: 8192 });
    await Promise.resolve();
    expect(isBrowserImageReady("https://media/neighbor")).toBe(false);
  }
  if (state === "shared" || state === "retained") expect(native.release).not.toHaveBeenCalledWith("neighbor");
  else expect(native.release).toHaveBeenCalledWith("neighbor");
  publish("neighbor", 3); // Persistence can update the projection after release.
  let confirm!: (live: boolean) => void;
  native.renew.mockReturnValueOnce(new Promise<boolean>(resolve => { confirm = resolve; }));
  const client = new QueryClient();
  const container = document.createElement("div");
  const root = createRoot(container);
  const pending = () => container.querySelector(".thumbnail__pending-image")?.getAttribute("src");
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={file} large /></QueryClientProvider>));
    expect(native.request).toHaveBeenCalledWith(file, "full", expect.any(AbortSignal), "loupe", 0, false);
    if (state === "retained") {
      expect(container.querySelector("img")?.getAttribute("src")).toBe("https://media/neighbor");
      await act(async () => confirm(true));
      return;
    }
    expect(container.querySelector("img")?.getAttribute("src")).toBe(retained?.url);
    expect(pending()).toBe(state === "shared" ? "https://media/neighbor" : undefined);
    if (state === "evicted") {
      // The mounted component's own retain is not a successful renewal.
      await act(async () => { publish("neighbor", 4); });
      expect(pending()).toBeUndefined();
    }
    if (state === "replaced") {
      await act(async () => { publish("restored", 5); });
      expect(pending()).toBe("https://media/restored");
    }
    await act(async () => confirm(state !== "expired"));
    if (state === "expired") {
      expect(pending()).toBeUndefined();
      await act(async () => { publish("restored", 5); });
    }
    expect(pending()).toBe(state === "expired" || state === "replaced" ? "https://media/restored" : "https://media/neighbor");
  } finally {
    await act(async () => root.unmount());
    otherReader?.();
    client.clear();
    clearImageProjections();
  }
});

it("uses the retained HIF loupe base even after its native thumbnail descriptor expires", async () => {
  const file = asset("loupe-base");
  const retained = await retainFolderThumbnail(file, input(120, 160));
  acceptImageProjection({
    path: file.path, sourceRevision: "source", stateRevision: 1, validAt: 1,
    status: "ready", level: "thumbnail",
    result: { path: "/expired.jpg", width: 120, height: 160, kind: "embedded", renderLevel: "thumbnail",
      resource: { resourceId: "expired", url: "oxy-media://localhost/resource/expired", mediaType: "image/jpeg" } },
  });
  const client = new QueryClient();
  const container = document.createElement("div");
  const root = createRoot(container);
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={file} large /></QueryClientProvider>));
    expect(container.querySelectorAll("img")).toHaveLength(1);
    expect(container.querySelector("img")?.getAttribute("src")).toBe(retained?.url);
    expect(container.querySelector(".thumbnail__pending-image")).toBeNull();
    expect(native.request).not.toHaveBeenCalled();
    expect(native.renew).not.toHaveBeenCalled();
  } finally {
    await act(async () => root.unmount());
    client.clear();
    clearImageProjections();
  }
});

it("releases the previous folder and rejects a snapshot finishing after invalidation", async () => {
  setBrowserImageResourceScope("directory-a");
  const file = asset("late");
  const ready = await retainFolderThumbnail(asset("ready"), input());
  let finish!: (value: Blob) => void;
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: () => new Promise<Blob>((resolve) => { finish = resolve; }) }));
  const pending = retainFolderThumbnail(file, input());
  await Promise.resolve();
  setBrowserImageResourceScope("directory-b");
  finish(new Blob(["late"]));
  expect(await pending).toBeUndefined();
  expect(getFolderThumbnailStats().count).toBe(0);
  expect(ready?.image.src).toBe("");
  expect(revokeUrl).toHaveBeenCalledWith(ready?.url);
});

it("detaches a large folder immediately and revokes old URLs in slices without touching a restored path", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    setBrowserImageResourceScope("many-a");
    const old = await Promise.all(Array.from({ length: 300 }, (_, i) => retainFolderThumbnail(asset(String(i)), input())));
    const first = asset("0");
    markBrowserImageReady("native", { width: 1, height: 1 }, undefined, "pin");
    const before = getFolderThumbnailStats();
    setBrowserImageResourceScope("many-b");
    await Promise.resolve();
    expect(native.release).toHaveBeenCalledWith("pin");
    expect(getFolderThumbnail(first)).toBeUndefined();
    expect(old.every(item => item?.image.src === "")).toBe(true);
    expect(getFolderThumbnailStats()).toMatchObject({
      generation: before.generation + 1, count: 0, retiringUrls: 300, retiringBytes: before.encodedBytes,
    });
    const restored = await retainFolderThumbnail(first, input());
    vi.advanceTimersToNextTimer();
    expect(revokeUrl.mock.calls.length).toBeGreaterThan(0);
    expect(revokeUrl.mock.calls.length).toBeLessThanOrEqual(128);
    vi.runAllTimers();
    expect(getFolderThumbnailStats()).toMatchObject({ count: 1, retiringUrls: 0, retiringBytes: 0 });
    expect(revokeUrl.mock.calls.map(([url]) => url)).toEqual(old.map(item => item?.url));
    expect(getFolderThumbnail(first)).toBe(restored);
    expect(restored?.image.src).toBe(restored?.url);
  } finally {
    clearFolderThumbnails();
    vi.useRealTimers();
  }
});

it("bounds tiny pending URLs by count and yields after a slow revoke", async () => {
  vi.useFakeTimers({ toFake: ["setTimeout", "clearTimeout", "performance"] });
  try {
    setBrowserImageResourceScope("tiny");
    const blob = new Blob(["x"]);
    for (let i = 0; i < 4097; i++) {
      const image = new DecodedImage();
      image.value = URL.createObjectURL(blob);
      image.naturalWidth = image.naturalHeight = 1;
      await retainFolderThumbnail(asset(String(i)), image as unknown as HTMLImageElement, undefined, undefined, blob);
    }
    setBrowserImageResourceScope("other");
    expect(getFolderThumbnailStats()).toMatchObject({ retiringUrls: 4096, retiringBytes: 4096 });
    expect(revokeUrl).toHaveBeenCalledOnce();
    revokeUrl.mockImplementationOnce(() => vi.advanceTimersByTime(1));
    vi.advanceTimersToNextTimer();
    expect(getFolderThumbnailStats().retiringUrls).toBe(4095);
    clearFolderThumbnails();
    expect(revokeUrl).toHaveBeenCalledTimes(4097);
    expect(vi.getTimerCount()).toBe(0);
  } finally {
    clearFolderThumbnails();
    vi.useRealTimers();
  }
});

it.each(["pagehide", "clear", "pressure", "hidden"])("bounds queued Blob bytes across switches and drains on %s", async reason => {
  const blob = new Blob([new Uint8Array(256 * 1024)]);
  vi.stubGlobal("fetch", vi.fn().mockResolvedValue({ ok: true, blob: async () => blob }));
  setBrowserImageResourceScope("limited-a");
  for (const next of ["limited-b", "limited-c"]) {
    await Promise.all(Array.from({ length: 150 }, (_, i) => retainFolderThumbnail(asset(String(i)), input())));
    setBrowserImageResourceScope(next);
    expect(getFolderThumbnailStats()).toMatchObject({ retiringUrls: 64, retiringBytes: 16 * 1024 * 1024 });
  }
  expect(revokeUrl).toHaveBeenCalledTimes(300 - 64);
  if (reason === "pagehide") window.dispatchEvent(new Event("pagehide"));
  else if (reason === "hidden") {
    vi.spyOn(document, "hidden", "get").mockReturnValue(true);
    document.dispatchEvent(new Event("visibilitychange"));
  } else if (reason === "pressure") markBrowserImageReady("oversized", { width: 16384, height: 16384 });
  else clearFolderThumbnails();
  expect(getFolderThumbnailStats()).toMatchObject({ retiringUrls: 0, retiringBytes: 0 });
  expect(revokeUrl).toHaveBeenCalledTimes(300);
  expect(new Set(revokeUrl.mock.calls.map(([url]) => url)).size).toBe(300);
});

it("separates Blob bytes, decoded pixels and invalid drawable references", async () => {
  await retainFolderThumbnail(asset("a"), input());
  await preloadFolderThumbnail(asset("b"), "https://media/b");
  const bytes = new Blob(["small-thumbnail"]).size;
  expect(getFolderThumbnailStats()).toMatchObject({
    count: 2, decodedBytes: 2 * 512 * 384 * 4, encodedBytes: 2 * bytes, unavailable: 0,
  });
  getFolderThumbnail(asset("b"))!.image.src = "";
  expect(getFolderThumbnailStats().unavailable).toBe(1);
  discardFolderThumbnail(asset("b").path);
  expect(getFolderThumbnailStats()).toMatchObject({ count: 1, encodedBytes: bytes, unavailable: 0 });
  clearFolderThumbnails();
  expect(getFolderThumbnailStats()).toMatchObject({ count: 0, encodedBytes: 0, decodedBytes: 0 });
});

it("does not let a late fetch replace a newer same-path thumbnail with the same timestamp", async () => {
  const original = asset("revision");
  const current = { ...original, sizeBytes: original.sizeBytes + 1 };
  let finish!: (value: Blob) => void;
  const late = new Promise<Blob>(resolve => { finish = resolve; });
  vi.mocked(fetch).mockResolvedValueOnce({ ok: true, blob: () => late } as Response);
  const stale = preloadFolderThumbnail(original, "https://media/before").catch(error => error.name);
  await Promise.resolve();
  expect(joinFolderThumbnailLoad(current)).toBeUndefined();
  expect(joinFolderThumbnailLoad({ ...original, modifiedAtMs: 2 })).toBeUndefined();
  const joining = joinFolderThumbnailLoad(original)?.catch(error => error.name);
  await preloadFolderThumbnail(current, "https://media/after");
  const ready = getFolderThumbnail(current);
  expect(ready).toBeDefined();
  finish(new Blob(["old"]));
  expect(await stale).toBe("AbortError");
  expect(await joining).toBe("AbortError");
  expect(getFolderThumbnail(current)).toBe(ready);
  expect(getFolderThumbnail(original)).toBeUndefined();
  expect(revokeUrl).not.toHaveBeenCalledWith(ready?.url);
});

it("prevents a retired snapshot from winning a discard and restore of the same source", async () => {
  const file = asset("undo");
  let finish!: (value: Blob) => void;
  const late = new Promise<Blob>(resolve => { finish = resolve; });
  vi.mocked(fetch).mockResolvedValueOnce({ ok: true, blob: () => late } as Response);
  const prior = retainFolderThumbnail(file, input());
  await Promise.resolve();
  discardFolderThumbnail(file.path);
  const restored = await retainFolderThumbnail(file, input());
  finish(new Blob(["retired"]));
  expect(await prior).toBeUndefined();
  expect(getFolderThumbnail(file)).toBe(restored);
  expect(revokeUrl).not.toHaveBeenCalledWith(restored?.url);
});

it("revokes a failed decode and permits a fresh preload of that thumbnail", async () => {
  vi.spyOn(DecodedImage.prototype, "decode").mockRejectedValueOnce(new Error("decode failed"));
  const file = asset("damaged");
  await expect(preloadFolderThumbnail(file, "https://media/bad")).rejects.toThrow("decode failed");
  expect(getFolderThumbnail(file)).toBeUndefined();
  expect(revokeUrl).toHaveBeenCalledOnce();
  await preloadFolderThumbnail(file, "https://media/retry");
  expect(getFolderThumbnail(file)).toBeDefined();
});
