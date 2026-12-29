// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act, StrictMode, useLayoutEffect } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import {
  clearBrowserImageResources,
  discardBrowserImageResource,
  markBrowserImageReady,
} from "@/lib/cache/browserImageCache";
import { acceptImageProjection, clearImageProjections, invalidateImageProjection } from "@/lib/projection/imageProjection";
import type { AssetSummary, PreviewPriority } from "@/types";
import { Thumbnail } from "./Thumbnail";

const apiMocks = vi.hoisted(() => ({
  tauri: false,
  folderThumbnail: undefined as { url: string; copiedFrom?: string; width: number; height: number } | undefined,
  generatedPreview: vi.fn(),
  renewMediaResource: vi.fn((_id: string) => Promise.resolve(true)),
  releaseMediaResource: vi.fn(() => Promise.resolve()),
  preloadFolderThumbnail: vi.fn<typeof import("@/lib/cache/folderThumbnailCache").preloadFolderThumbnail>(() => Promise.resolve()),
}));

vi.mock("@/lib/api", () => ({
  isTauri: () => apiMocks.tauri,
  generatedPreview: apiMocks.generatedPreview,
  previewUrl: (asset: AssetSummary) => asset.path,
  renewMediaResource: apiMocks.renewMediaResource,
  releaseMediaResource: apiMocks.releaseMediaResource,
}));
vi.mock("@tauri-apps/api/core", () => ({ convertFileSrc: (path: string) => path }));
// Canvas/Blob snapshots are covered by folderThumbnailCache tests and the real
// browser probe; these tests isolate the existing native-image lease lifecycle.
vi.mock("@/lib/cache/folderThumbnailCache", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/cache/folderThumbnailCache")>(),
  preloadFolderThumbnail: apiMocks.preloadFolderThumbnail,
  getFolderThumbnail: () => undefined,
  useFolderThumbnail: () => apiMocks.folderThumbnail,
}));

const asset: AssetSummary = {
  id: "a", path: "/photos/a.hif", name: "a.hif", extension: "hif",
  kind: "heif", sizeBytes: 100, modifiedAtMs: 1, hasSidecar: false,
};
const url = "/cache/a.jpg";
let container: HTMLDivElement;
let root: Root;
let client: QueryClient;

function project(revision: number, resourceId?: string) {
  acceptImageProjection({
    path: asset.path, sourceRevision: "source-1", stateRevision: revision,
    validAt: 1, status: "ready", level: "thumbnail",
    result: {
      path: url,
      width: 160,
      height: 120,
      kind: "embedded",
      renderLevel: "thumbnail",
      ...(resourceId ? {
        resource: {
          resourceId,
          url: `oxy-media://localhost/resource/${resourceId}`,
          mediaType: "image/jpeg",
        },
      } : {}),
    },
  });
}

const rawFirst = { ...asset, kind: "raw" as const, path: "/photos/first.cr2" };
function publishRaw(level: "thumbnail" | "full", resourceId = `first-${level}`, raw = rawFirst) {
  acceptImageProjection({
    path: raw.path, sourceRevision: "source", stateRevision: 1, validAt: 1, status: "ready", level,
    result: { path: `/cache/${resourceId}.jpg`, width: 100, height: 100, kind: "embedded", renderLevel: level,
      resource: { resourceId, url: `oxy-media://localhost/resource/${resourceId}`, mediaType: "image/jpeg" } },
  });
}

async function render(priority: PreviewPriority, currentAsset = asset, enabled = true) {
  await act(async () => {
    root.render(
      <StrictMode>
        <QueryClientProvider client={client}>
          <Thumbnail asset={currentAsset} priority={priority} enabled={enabled} />
        </QueryClientProvider>
      </StrictMode>,
    );
  });
}

beforeEach(() => {
  apiMocks.tauri = false;
  apiMocks.folderThumbnail = undefined;
  apiMocks.generatedPreview.mockReset();
  apiMocks.preloadFolderThumbnail.mockReset();
  apiMocks.renewMediaResource.mockClear();
  apiMocks.releaseMediaResource.mockClear();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("__OXY_DEBUG__", false);
  vi.spyOn(navigator, "userAgent", "get").mockReturnValue("Windows");
  clearImageProjections();
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
  project(1);
});

afterEach(async () => {
  await act(async () => root.unmount());
  client.clear();
  container.remove();
  clearImageProjections();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  delete (HTMLImageElement.prototype as Partial<HTMLImageElement>).decode;
});

describe("filmstrip thumbnail display retention", () => {
  it.each(["interim", "satisfied"] as const)("reports cached %s readiness during layout only for Full", async satisfaction => {
    const raw = { ...asset, kind: "raw" as const, path: "/photos/next.arw" };
    acceptImageProjection({ path: raw.path, sourceRevision: "source", stateRevision: 1,
      validAt: 1, status: "ready", level: "full", result: {
        path: url, width: 4000, height: 6000, kind: "embedded", renderLevel: "full", satisfaction,
      } });
    markBrowserImageReady(url, { width: 4000, height: 6000 });
    const full = vi.fn();
    let readyAtLayout = false;
    function Viewer() {
      useLayoutEffect(() => { readyAtLayout = full.mock.calls.length > 0; }, []);
      return <Thumbnail asset={raw} large onFullReady={full} />;
    }
    await act(async () => root.render(<QueryClientProvider client={client}><Viewer /></QueryClientProvider>));
    expect(readyAtLayout).toBe(satisfaction === "satisfied");
    if (satisfaction === "interim") expect(full).not.toHaveBeenCalled();
  });

  it("keeps the largest Interim above the folder thumbnail until final browser decode completes", async () => {
    apiMocks.folderThumbnail = { url: "blob:retained-small", width: 341, height: 512 };
    const raw = { ...asset, kind: "raw" as const, path: "/photos/interim.rw2" };
    const stage = (revision: number, satisfaction: "interim" | "satisfied") => acceptImageProjection({
      path: raw.path, sourceRevision: "source", stateRevision: revision, validAt: 1, status: "ready", level: "full",
      result: { path: `/cache/${satisfaction}.jpg`, width: 4000, height: 6000,
        kind: "embedded", renderLevel: "full", satisfaction },
    });
    stage(1, "interim");
    await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={raw} large /></QueryClientProvider>));
    const visible = () => container.querySelector("img:not(.thumbnail__pending-image)")?.getAttribute("src");
    expect(visible()).toBe("blob:retained-small");
    await act(async () => container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load")));
    expect(visible()).toBe("/cache/interim.jpg");
    let finishDecode: (() => void) | undefined;
    Object.defineProperty(HTMLImageElement.prototype, "decode", { configurable: true,
      value: () => new Promise<void>((resolve) => { finishDecode = resolve; }) });
    await act(async () => stage(2, "satisfied"));
    expect(visible()).toBe("/cache/interim.jpg");
    await act(async () => container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load")));
    expect(visible()).toBe("/cache/interim.jpg");
    await act(async () => finishDecode!());
    expect(visible()).toBe("/cache/satisfied.jpg");
  });
  it("keeps the displayed RAW full image through a retry and reports an eventual failure", async () => {
    apiMocks.tauri = true;
    clearImageProjections();
    const raw = { ...asset, kind: "raw" as const, path: "/photos/retry.arw" };
    const status = vi.fn();
    const fullUrl = "/cache/raw-full.jpg";
    markBrowserImageReady(fullUrl, { width: 4688, height: 7028 });
    acceptImageProjection({ path: raw.path, sourceRevision: "original", stateRevision: 1,
      validAt: 1, status: "ready", level: "full", result: { path: fullUrl, width: 4688, height: 7028,
        kind: "developed", renderLevel: "full", satisfaction: "satisfied" } });
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={raw} large onRawPreviewStatus={status} />
    </QueryClientProvider>));
    expect(status).toHaveBeenLastCalledWith({ state: "fullReady", width: 4688, height: 7028 });
    await act(async () => invalidateImageProjection(raw.path, "full"));
    expect(container.querySelector(".thumbnail__displayed-image")?.getAttribute("src")
      ?? container.querySelector("img")?.getAttribute("src")).toBe(fullUrl);
    expect(status).toHaveBeenLastCalledWith({ state: "developingFull" });
    await act(async () => acceptImageProjection({ path: raw.path, sourceRevision: "retry", stateRevision: 2,
      validAt: 2, status: "error", level: "full", error: "decode failed" }));
    expect(status).toHaveBeenLastCalledWith({ state: "fullFailed" });
    expect(container.querySelector("img")?.getAttribute("src")).toBe(fullUrl);
  });
  it("keeps a cached RAW full Interim in developing state", async () => {
    apiMocks.tauri = true;
    clearImageProjections();
    const raw = { ...asset, kind: "raw" as const };
    const status = vi.fn();
    markBrowserImageReady(url, { width: 341, height: 512 });
    for (const level of ["thumbnail", "full"] as const) {
      acceptImageProjection({
        path: raw.path, sourceRevision: "source-1", stateRevision: 1,
        validAt: 1, status: "ready", level,
        result: { path: url, width: 341, height: 512, kind: "embedded",
          renderLevel: level, satisfaction: level === "full" ? "interim" : "satisfied" },
      });
    }
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={raw} large onRawPreviewStatus={status} />
    </QueryClientProvider>));
    expect(status).toHaveBeenLastCalledWith({ state: "developingFull" });
    expect(status.mock.calls.some(([value]) => value.state === "fullReady")).toBe(false);
    clearBrowserImageResources();
  });

  it("retains an available full resource while the thumbnail is still loading", async () => {
    apiMocks.tauri = true;
    clearImageProjections();
    const jpeg = { ...asset, kind: "jpeg" as const };
    for (const level of ["thumbnail", "full"] as const) {
      acceptImageProjection({
        path: jpeg.path, sourceRevision: "source-1", stateRevision: 1,
        validAt: 1, status: "ready", level,
        result: {
          path: `/cache/${level}.jpg`, width: level === "full" ? 7008 : 342,
          height: level === "full" ? 4672 : 512, kind: "embedded", renderLevel: level,
          resource: { resourceId: `awaiting-${level}`, url: `oxy-media://localhost/resource/awaiting-${level}`, mediaType: "image/jpeg" },
        },
      });
    }
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={jpeg} large />
    </QueryClientProvider>));
    expect(container.querySelector(".thumbnail__pending-image")?.getAttribute("src")).toContain("awaiting-thumbnail");
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("awaiting-full");
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("awaiting-full");
  });

  it.each(["thumbnail", "full"])("keeps the first Full decode mounted without a filmstrip when %s finishes first", async first => {
    apiMocks.tauri = true;
    const full = vi.fn();
    let decoded!: () => void;
    const decode = vi.fn(() => new Promise<void>(resolve => { decoded = resolve; }));
    Object.defineProperty(HTMLImageElement.prototype, "decode", { configurable: true, value: decode });
    const mount = () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={rawFirst} large onFullReady={full} />
    </QueryClientProvider>);
    publishRaw("full");
    await act(async () => mount());
    const pending = container.querySelector<HTMLImageElement>(".thumbnail__pending-image")!;
    expect(pending.src).toContain("first-full");
    await act(async () => pending.dispatchEvent(new Event("load")));
    let retained!: () => void;
    apiMocks.preloadFolderThumbnail.mockReturnValueOnce(new Promise<void>(resolve => { retained = resolve; }));
    await act(async () => publishRaw("thumbnail"));
    expect(pending.isConnected).toBe(true);
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("first-thumbnail");
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("first-full");
    expect(apiMocks.preloadFolderThumbnail.mock.calls[0]?.[1]).toContain("first-thumbnail");
    const showThumbnail = async () => {
      apiMocks.folderThumbnail = { url: "blob:first", width: 100, height: 100 };
      await act(async () => { retained(); mount(); });
      expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("first-thumbnail");
    };
    if (first === "thumbnail") {
      await showThumbnail();
      expect(container.querySelector("img")?.src).toBe("blob:first");
      expect(full).not.toHaveBeenCalled();
    }
    await act(async () => decoded());
    expect(full).toHaveBeenCalled();
    if (first === "full") await showThumbnail();
    expect(container.querySelector("img")).toBe(pending);
    expect(pending.classList.contains("thumbnail__pending-image")).toBe(false);
    expect(decode).toHaveBeenCalledTimes(1);
    expect(apiMocks.generatedPreview.mock.calls.map(([, level]) => level)).toEqual(["full"]);
  });

  it.each(["load", "decode", "renew"])("keeps a healthy Full after the first thumbnail fails to %s", async failure => {
    apiMocks.tauri = true;
    const ready = vi.fn();
    const error = vi.fn();
    publishRaw("thumbnail");
    publishRaw("full");
    if (failure === "renew") {
      apiMocks.renewMediaResource.mockImplementation(async id => id !== "first-thumbnail");
    }
    if (failure === "decode") {
      Object.defineProperty(HTMLImageElement.prototype, "decode", { configurable: true,
        value: vi.fn().mockRejectedValueOnce(new Error("stale base")).mockResolvedValue(undefined) });
    }
    try {
      await act(async () => root.render(<QueryClientProvider client={client}>
        <Thumbnail asset={rawFirst} large onFullReady={ready} onPreviewError={error} />
      </QueryClientProvider>));
      if (failure !== "renew") {
        const base = container.querySelector("img")!;
        expect(base.src).toContain("first-thumbnail");
        await act(async () => base.dispatchEvent(new Event(failure === "load" ? "error" : "load")));
      }
      const full = container.querySelector("img")!;
      expect(full?.src).toContain("first-full");
      expect(ready).not.toHaveBeenCalled();
      expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("first-full");
      await act(async () => full.dispatchEvent(new Event("load")));
      expect(ready).toHaveBeenCalledTimes(1);
      expect(error).toHaveBeenLastCalledWith(undefined);
      expect(apiMocks.generatedPreview.mock.calls.map(([, level]) => level)).toEqual(["full"]);
      expect(apiMocks.preloadFolderThumbnail).not.toHaveBeenCalled();
    } finally {
      apiMocks.renewMediaResource.mockResolvedValue(true);
    }
  });

  it("advances to a late Full after a failed base without retrying it on a second failure", async () => {
    const ready = vi.fn();
    publishRaw("thumbnail");
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={rawFirst} large onFullReady={ready} />
    </QueryClientProvider>));
    const fail = async () => act(async () => container.querySelector("img")!.dispatchEvent(new Event("error")));
    await fail();
    expect(container.querySelector("img")).toBeNull();
    await act(async () => publishRaw("full"));
    expect(container.querySelector("img")?.src).toContain("first-full");
    await fail();
    expect(container.querySelector("img")).toBeNull();
    expect(ready).not.toHaveBeenCalled();
  });

  it("keeps a painted thumbnail when its renewal fails during Full decode", async () => {
    const ready = vi.fn();
    let expire!: (live: boolean) => void;
    apiMocks.renewMediaResource.mockImplementation(id => id === "first-thumbnail"
      ? new Promise(resolve => { expire = resolve; }) : Promise.resolve(true));
    try {
      publishRaw("thumbnail");
      publishRaw("full");
      await act(async () => root.render(<QueryClientProvider client={client}>
        <Thumbnail asset={rawFirst} large onFullReady={ready} />
      </QueryClientProvider>));
      const base = container.querySelector("img")!;
      await act(async () => base.dispatchEvent(new Event("load")));
      const full = container.querySelector(".thumbnail__pending-image")!;
      expect(apiMocks.renewMediaResource).toHaveBeenCalledTimes(2);
      await act(async () => expire(false));
      expect(base.isConnected).toBe(true);
      expect(full.isConnected).toBe(true);
      expect(apiMocks.generatedPreview).not.toHaveBeenCalled();
      await act(async () => full.dispatchEvent(new Event("load")));
      expect(ready).toHaveBeenCalledTimes(1);
    } finally {
      apiMocks.renewMediaResource.mockResolvedValue(true);
    }
  });

  it("falls back to the late thumbnail when the first Full fails", async () => {
    const ready = vi.fn();
    publishRaw("full");
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={rawFirst} large onFullReady={ready} />
    </QueryClientProvider>));
    const pending = container.querySelector("img")!;
    await act(async () => publishRaw("thumbnail"));
    await act(async () => pending.dispatchEvent(new Event("error")));
    const base = container.querySelector("img")!;
    expect(base.src).toContain("first-thumbnail");
    await act(async () => base.dispatchEvent(new Event("load")));
    expect(container.querySelector(".thumbnail__pending-image")).toBeNull();
    expect(ready).not.toHaveBeenCalled();
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("first-full");
  });

  it("does not copy an identical late URL or carry Full priority to another selection", async () => {
    const mount = (raw: AssetSummary) => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={raw} large />
    </QueryClientProvider>);
    publishRaw("full");
    await act(async () => mount(rawFirst));
    const pending = container.querySelector("img")!;
    await act(async () => publishRaw("thumbnail", "first-full"));
    expect(apiMocks.preloadFolderThumbnail).not.toHaveBeenCalled();
    expect(container.querySelector("img")).toBe(pending);
    const other = { ...rawFirst, id: "b", path: "/photos/other.cr2" };
    publishRaw("full", "first-full", other);
    publishRaw("thumbnail", "other-base", other);
    await act(async () => mount(other));
    expect(pending.isConnected).toBe(false);
    expect(container.querySelector("img")?.src).toContain("other-base");
  });

  it("reveals loupe only after decoding and ignores an unmounted late decode", async () => {
    apiMocks.tauri = true;
    clearImageProjections();
    const ready: (() => void)[] = [];
    Object.defineProperty(HTMLImageElement.prototype, "decode", {
      configurable: true,
      value: vi.fn(() => new Promise<void>((resolve) => ready.push(resolve))),
    });
    const loaded = vi.fn();
    const mount = async (id: string) => act(async () => {
      acceptImageProjection({ path: `/photos/${id}.jpg`, sourceRevision: id, stateRevision: 1,
        validAt: 1, status: "ready", level: "full", result: {
          path: `/photos/${id}.jpg`, width: 2400, height: 1600, kind: "original", renderLevel: "full",
        } });
      root.render(
      <QueryClientProvider client={client}>
        <Thumbnail asset={{ ...asset, id, kind: "jpeg", path: `/photos/${id}.jpg` }} large onImageLoad={loaded} />
      </QueryClientProvider>,
      );
    });
    await mount("old");
    const old = container.querySelector(".thumbnail__pending-image")!;
    expect(old.getAttribute("decoding")).toBe("async");
    await act(async () => old.dispatchEvent(new Event("load")));
    expect(loaded).not.toHaveBeenCalled();
    await mount("new");
    const current = container.querySelector(".thumbnail__pending-image")!;
    await act(async () => current.dispatchEvent(new Event("load")));
    await act(async () => ready[0]());
    expect(loaded).not.toHaveBeenCalled();
    await act(async () => ready[1]());
    expect(loaded).toHaveBeenCalled();
    expect(container.querySelector("img")?.getAttribute("src")).toBe("/photos/new.jpg");
    delete (HTMLImageElement.prototype as Partial<HTMLImageElement>).decode;
  });
  it("starts loupe full without a thumbnail and aborts each previous selection", async () => {
    apiMocks.tauri = true;
    clearImageProjections();
    apiMocks.generatedPreview.mockImplementation((_asset: AssetSummary, _level: string, signal: AbortSignal) =>
      new Promise((_resolve, reject) => signal.addEventListener("abort", () => reject(signal.reason), { once: true })));
    const mountLoupe = async (id: string) => {
      await act(async () => root.render(<QueryClientProvider client={client}>
        <Thumbnail asset={{ ...asset, id, path: `/photos/${id}.arw`, kind: "raw" }} large />
      </QueryClientProvider>));
    };
    for (const id of ["a", "b", "c", "a"]) {
      await mountLoupe(id);
      const calls = apiMocks.generatedPreview.mock.calls;
      expect(calls.length).toBeGreaterThan(0);
      expect(calls.every((call) => call[1] === "full")).toBe(true);
      expect(calls.at(-1)![0].id).toBe(id);
      expect(calls.at(-1)![2].aborted).toBe(false);
      expect(calls.slice(0, -1).every((call) => call[2].aborted)).toBe(true);
    }
  });

  it("uses an existing HEIF thumbnail base without issuing a thumbnail request", async () => {
    apiMocks.tauri = true;
    markBrowserImageReady(url, { width: 160, height: 120 });
    await act(async () => root.render(<QueryClientProvider client={client}>
      <Thumbnail asset={asset} large />
    </QueryClientProvider>));
    expect(container.querySelector("img")?.getAttribute("src")).toBe(url);
    // HEIF full is owned by HeifTileCanvas; its base is a read-only observer.
    expect(apiMocks.generatedPreview).not.toHaveBeenCalled();
  });

  it("retains the displayed geometry until replacement pixels load, including a cache remount", async () => {
    const geometry = {
      displaySize: { width: 7008, height: 4672 },
      contentRect: { x: 0, y: 7, width: 160, height: 106 },
    };
    const publish = (revision: number, path: string, padded: boolean) => acceptImageProjection({
      path: asset.path, sourceRevision: "source-1", stateRevision: revision,
      validAt: 1, status: "ready", level: "thumbnail",
      result: { path, width: 160, height: 120, kind: "embedded", renderLevel: "thumbnail",
        geometry: padded ? geometry : undefined },
    });
    publish(2, url, true);
    markBrowserImageReady(url, { width: 160, height: 120 });
    await render("loupe");
    const content = container.querySelector<HTMLImageElement>(".thumbnail__content img")!;
    expect(content.src).toContain(url);
    expect(parseFloat(content.style.top)).toBeCloseTo(-7 / 106 * 100);
    // A new projection describes different pixels. The retained image must
    // keep its crop while that replacement remains hidden and undecoded.
    await act(async () => publish(3, "/cache/replacement.jpg", false));
    expect(container.querySelector(".thumbnail__content img")).toBe(content);
    const pending = container.querySelector<HTMLImageElement>(".thumbnail__pending-image")!;
    Object.defineProperties(pending, { naturalWidth: { value: 160 }, naturalHeight: { value: 120 } });
    await act(async () => pending.dispatchEvent(new Event("load")));
    expect(container.querySelector(".thumbnail__content")).toBeNull();
    expect(container.querySelector("img")?.src).toContain("/cache/replacement.jpg");
    await act(async () => root.render(null));
    await render("visible");
    expect(container.querySelector(".thumbnail__content")).toBeNull();
    expect(container.querySelector("img")?.src).toContain("/cache/replacement.jpg");
  });

  it("does not hide a cached image when deselection follows a projection update", async () => {
    markBrowserImageReady(url, { width: 160, height: 120 });
    await render("loupe");
    const image = container.querySelector("img");
    expect(image?.className).not.toContain("thumbnail__pending-image");

    // A newer projection invalidates the shared browser cache. The mounted
    // image is already visible and must not depend on another load event.
    await act(async () => project(2));
    await render("visible");
    expect(container.querySelector("img")).toBe(image);
    expect(image?.className).not.toContain("thumbnail__pending-image");
    expect(container.querySelector(".thumbnail__fallback")).toBeNull();
  });

  it("paints a decoded image immediately when a virtual item remounts during scrolling", async () => {
    markBrowserImageReady(url, { width: 160, height: 120 });
    await render("nearby", asset, false);

    const image = container.querySelector("img");
    expect(image?.getAttribute("src")).toBe(url);
    expect(image?.className).not.toContain("thumbnail__pending-image");
    expect(container.querySelector(".thumbnail__fallback")).toBeNull();
  });

  it("leaves a background thumbnail lease to its producer while a nearby card is deferred", async () => {
    apiMocks.tauri = true;
    await render("nearby", asset, false);
    await act(async () => project(2, "preload"));
    expect(apiMocks.generatedPreview).not.toHaveBeenCalled();
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("preload");
    expect(apiMocks.renewMediaResource).not.toHaveBeenCalledWith("preload");
    apiMocks.folderThumbnail = {
      url: "blob:warm", copiedFrom: "http://oxy-media.localhost/resource/preload", width: 160, height: 120,
    };
    await render("visible");
    expect(container.querySelector("img")?.getAttribute("src")).toBe("blob:warm");
    expect(apiMocks.generatedPreview).not.toHaveBeenCalled();
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("preload");
  });

  it("retains a prepared image after cache eviction while loading is disabled", async () => {
    markBrowserImageReady(url, { width: 160, height: 120 });
    await render("loupe");
    const image = container.querySelector("img");
    discardBrowserImageResource(url);
    await render("nearby", asset, false);
    expect(container.querySelector("img")).toBe(image);
    expect(container.querySelector(".thumbnail__fallback")).toBeNull();
  });

  it("still promotes a cold pending image and retains it across priority changes", async () => {
    await render("visible");
    const image = container.querySelector("img");
    expect(image?.className).toContain("thumbnail__pending-image");
    await act(async () => image?.dispatchEvent(new Event("load")));
    expect(container.querySelector(".thumbnail__fallback")).toBeNull();
    expect(image?.className).not.toContain("thumbnail__pending-image");
    discardBrowserImageResource(url);
    await render("loupe");
    await render("visible");
    expect(container.querySelector("img")).toBe(image);
    expect(image?.className).not.toContain("thumbnail__pending-image");
  });

  it("renews the active resource and releases it when the projection changes", async () => {
    project(2, "resource-1");
    await render("visible");
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("resource-1");

    await act(async () => project(3, "resource-2"));
    await render("visible");
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("resource-1");
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("resource-2");
  });

  it("leases the thumbnail base until full loads", async () => {
    const raw = { ...asset, kind: "raw" as const, path: "/photos/a.arw" };
    const projectStage = (level: "thumbnail" | "preview" | "full", revision = 1) => {
      acceptImageProjection({
        path: raw.path, sourceRevision: "source", stateRevision: revision,
        validAt: 1, status: "ready", level,
        result: { path: `/cache/${level}.jpg`, width: 100, height: 100,
          kind: "embedded", renderLevel: level,
          resource: { resourceId: level, url: `oxy-media://localhost/resource/${level}`, mediaType: "image/jpeg" },
        },
      });
    };
    projectStage("thumbnail");
    const mount = () => root.render(<StrictMode><QueryClientProvider client={client}>
      <Thumbnail asset={raw} large />
    </QueryClientProvider></StrictMode>);
    await act(async () => mount());
    await act(async () => container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load")));
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("thumbnail");
    await act(async () => projectStage("full"));
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("full");
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("thumbnail");
    await act(async () => container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load")));
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("thumbnail");
    apiMocks.renewMediaResource.mockClear();
    await act(async () => projectStage("thumbnail", 2));
    expect(apiMocks.renewMediaResource).not.toHaveBeenCalledWith("thumbnail");
    expect(container.querySelectorAll("img")).toHaveLength(1);
  });

  it("does not release the same transferred thumbnail again on each warm remount", async () => {
    project(2, "copied");
    apiMocks.folderThumbnail = {
      url: "blob:copy", copiedFrom: "http://oxy-media.localhost/resource/copied", width: 160, height: 120,
    };
    for (let i = 0; i < 2; i++) {
      await render("visible");
      expect(container.querySelector("img")?.getAttribute("src")).toBe("blob:copy");
      await act(async () => root.render(null));
    }
    expect(apiMocks.renewMediaResource).not.toHaveBeenCalled();
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalled();
    await render("visible");
    // A different descriptor arriving behind the same Blob still needs release.
    await act(async () => project(3, "late"));
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("late");
  });

  it("skips query observers on a warm virtual mount and resumes after invalidation", async () => {
    apiMocks.tauri = true;
    apiMocks.folderThumbnail = { url: "blob:warm", width: 160, height: 120 };
    await render("nearby", asset, false);
    await render("visible");
    expect(container.querySelector("img")?.getAttribute("src")).toBe("blob:warm");
    expect(client.getQueryCache().getAll()).toHaveLength(0);
    expect(apiMocks.generatedPreview).not.toHaveBeenCalled();

    apiMocks.folderThumbnail = undefined;
    await render("visible");
    expect(container.querySelector('img[src="blob:warm"]')).toBeNull();
    // StrictMode replays the first subscription. Only the live request may survive.
    const calls = apiMocks.generatedPreview.mock.calls;
    expect(calls.filter(([, , signal]) => !signal.aborted)).toHaveLength(1);
    expect(calls.at(-1)?.slice(0, 2)).toEqual([asset, "thumbnail"]);
  });

  it("starts a nearby folder copy before the first load event and keeps its lease on departure", async () => {
    apiMocks.tauri = true;
    let finish!: () => void;
    const transfer = new Promise<void>(resolve => { finish = resolve; });
    apiMocks.preloadFolderThumbnail.mockReturnValue(transfer);
    await render("nearby");
    await act(async () => project(2, "nearby-copy"));
    expect(apiMocks.preloadFolderThumbnail).toHaveBeenCalledWith(
      asset, "http://oxy-media.localhost/resource/nearby-copy", undefined,
    );
    expect(container.querySelector(".thumbnail__pending-image")).toBeNull();
    await act(async () => root.render(null));
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("nearby-copy");
    await act(async () => finish());
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("nearby-copy");
  });

  it("allows a promoted card to load directly while its folder copy is pending", async () => {
    apiMocks.tauri = true;
    let finish!: () => void;
    apiMocks.preloadFolderThumbnail.mockReturnValue(new Promise<void>(resolve => { finish = resolve; }));
    project(2, "selected");
    await render("nearby");
    await render("visible");
    expect(container.querySelector(".thumbnail__pending-image")?.getAttribute("src"))
      .toContain("/resource/selected");
    await act(async () => finish());
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("selected");
  });

  it("falls back to the original nearby image if its folder transfer fails", async () => {
    apiMocks.tauri = true;
    vi.spyOn(console, "warn").mockImplementation(() => {});
    apiMocks.preloadFolderThumbnail.mockRejectedValue(new Error("read failed"));
    project(2, "retry");
    await render("nearby");
    expect(container.querySelector(".thumbnail__pending-image")?.getAttribute("src")).toContain("/resource/retry");
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("retry");
  });

  it.each(["replaced", "same", "failed", "promoted"])(
    "waits for a nearby thumbnail refresh before retrying a failed copy URL (%s)", async outcome => {
      apiMocks.tauri = true;
      vi.spyOn(console, "warn").mockImplementation(() => {});
      project(2, "old");
      await render("nearby", asset, false);
      let finish!: () => void;
      apiMocks.generatedPreview.mockImplementation(async () => {
        await new Promise<void>(resolve => { finish = resolve; });
        if (outcome === "failed") throw new Error("refresh failed");
        project(3, outcome === "replaced" ? "fresh" : "old");
      });
      apiMocks.preloadFolderThumbnail.mockRejectedValueOnce(new Error("read failed"));
      const pending = () => container.querySelector(".thumbnail__pending-image")?.getAttribute("src");
      await render("nearby");
      expect(pending()).toBeUndefined();
      if (outcome === "promoted") {
        await render("visible");
        expect(pending()).toContain("/resource/old");
      }
      await act(async () => {
        finish();
        await vi.waitFor(() => expect(client.isFetching()).toBe(0), { interval: 5 });
      });
      expect(apiMocks.generatedPreview).toHaveBeenCalledOnce();
      expect(apiMocks.renewMediaResource.mock.calls.filter(([id]) => id === "old")).toHaveLength(1);
      if (outcome === "replaced") {
        expect(pending()).toBeUndefined();
        expect(apiMocks.preloadFolderThumbnail).toHaveBeenLastCalledWith(
          asset, "http://oxy-media.localhost/resource/fresh", undefined,
        );
      } else {
        expect(pending()).toContain("/resource/old");
      }
    },
  );

  it("keeps the visible transfer alive after unmount and general image eviction", async () => {
    let finish!: () => void;
    apiMocks.preloadFolderThumbnail.mockReturnValueOnce(new Promise<void>(resolve => { finish = resolve; }));
    project(2, "copying");
    await render("visible");
    await act(async () => container.querySelector("img")!.dispatchEvent(new Event("load")));
    await act(async () => root.render(null));
    discardBrowserImageResource("http://oxy-media.localhost/resource/copying");
    await Promise.resolve();
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("copying");
    await act(async () => finish());
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("copying");
  });

  it("preserves the displayed resource ID across projection replacement until load", async () => {
    project(2, "old");
    await render("visible");
    await act(async () => container.querySelector("img")!.dispatchEvent(new Event("load")));
    await act(async () => project(3, "new"));
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("old");
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("new");
    await act(async () => container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load")));
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("old");
    await act(async () => clearBrowserImageResources());
    expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith("old");
  });

  it("leases a replacement on its first commit after a stale image fails", async () => {
    project(2, "evicted");
    await render("nearby");
    await act(async () => container.querySelector("img")!.dispatchEvent(new Event("error")));
    expect(container.querySelector("img")).toBeNull();
    await act(async () => project(3, "replacement"));
    expect(container.querySelector("img")?.getAttribute("src")).toContain("replacement");
    expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("replacement");
    expect(apiMocks.releaseMediaResource).not.toHaveBeenCalledWith("replacement");
  });

  it.each(["live", "expired", "ipc", "replaced"])(
    "checks a released thumbnail before a visible remount reads the old URL (%s)", async outcome => {
      const id = "return-" + outcome;
      project(2, id);
      await render("visible");
      expect(container.querySelector("img")?.getAttribute("src")).toContain(id);
      await act(async () => root.render(null));
      expect(apiMocks.releaseMediaResource).toHaveBeenCalledWith(id);

      let finish!: () => void;
      const wait = new Promise<void>(resolve => { finish = resolve; });
      apiMocks.renewMediaResource.mockImplementation(async resource => {
        if (resource !== id) return true;
        await wait;
        if (outcome === "ipc") throw new Error("IPC unavailable");
        return outcome === "live";
      });
      try {
        apiMocks.generatedPreview.mockImplementation(async () => {
          if (outcome === "expired") project(3, "refreshed");
        });
        await render("visible");
        expect(container.querySelector("img")).toBeNull();
        if (outcome === "replaced") {
          await act(async () => project(3, "refreshed"));
          expect(container.querySelector("img")?.getAttribute("src")).toContain("refreshed");
        }
        await act(async () => finish());
        const replace = outcome === "expired" || outcome === "replaced";
        expect(container.querySelector("img")?.getAttribute("src")).toContain(replace ? "refreshed" : id);
        expect(apiMocks.generatedPreview).toHaveBeenCalledTimes(outcome === "expired" || outcome === "ipc" ? 1 : 0);
      } finally {
        apiMocks.renewMediaResource.mockResolvedValue(true);
      }
    },
  );

  it.each([true, false])("looks up a released nearby URL without copying it (deferred %s)", async deferred => {
    const id = "abandoned-copy-" + deferred;
    project(2, id);
    await render("visible");
    await act(async () => root.render(null));
    apiMocks.tauri = true;
    if (deferred) await render("nearby", asset, false);
    apiMocks.renewMediaResource.mockImplementation(async resource => resource !== id);
    let finish!: () => void;
    const wait = new Promise<void>(resolve => { finish = resolve; });
    apiMocks.generatedPreview.mockImplementation(async () => { await wait; project(3, "recovered-copy"); });
    try {
      await render("nearby");
      // StrictMode remounts abort the first query. Only one lookup can still deliver.
      const lookups = apiMocks.generatedPreview.mock.calls;
      expect(lookups.filter(([, , signal]) => !signal.aborted)).toHaveLength(1);
      if (deferred) expect(lookups).toHaveLength(1);
      expect(apiMocks.preloadFolderThumbnail).not.toHaveBeenCalled();
      expect(container.querySelector("img")).toBeNull();
      await act(async () => finish());
      expect(apiMocks.preloadFolderThumbnail).toHaveBeenCalledExactlyOnceWith(
        asset, "http://oxy-media.localhost/resource/recovered-copy", undefined,
      );
    } finally {
      apiMocks.renewMediaResource.mockResolvedValue(true);
    }
  });

  it("refetches an expired descriptor once and renews active images every ten seconds", async () => {
    vi.useFakeTimers();
    try {
      project(2, "stale");
      apiMocks.renewMediaResource.mockImplementation((id) => Promise.resolve(id !== "stale"));
      apiMocks.generatedPreview.mockImplementation(async () => { project(3, "fresh"); });
      await render("visible");
      expect(apiMocks.generatedPreview).toHaveBeenCalledTimes(1);
      expect(client.getQueryCache().getAll().some((query) => query.state.status === "error")).toBe(false);
      await act(async () => vi.advanceTimersByTimeAsync(10_000));
      expect(apiMocks.renewMediaResource).toHaveBeenCalledWith("fresh");
      expect(apiMocks.generatedPreview).toHaveBeenCalledTimes(1);
      expect(container.querySelector("img")?.getAttribute("src")).toContain("fresh");
    } finally { vi.useRealTimers(); apiMocks.renewMediaResource.mockResolvedValue(true); }
  });

  it.each(["cancelled", "satisfied", "error"] as const)(
    "resumes only an abandoned RAW Full upgrade on return (%s)", async outcome => {
      apiMocks.tauri = true;
      const full = vi.fn();
      const projection = { path: rawFirst.path, sourceRevision: "raw", validAt: 1, level: "full" } as const;
      const publish = (stateRevision: number, satisfaction: "interim" | "satisfied") => {
        const resource = { resourceId: satisfaction, url: `https://media/${satisfaction}`, mediaType: "image/jpeg" };
        const result = { path: "", width: 800, height: 600, kind: "embedded", renderLevel: "full", resource, satisfaction } as const;
        acceptImageProjection({ ...projection, stateRevision, status: "ready", result });
        return { ...result, url: resource.url };
      };
      apiMocks.generatedPreview.mockImplementationOnce(async () => publish(1, "interim"))
        .mockImplementationOnce(async () => publish(2, "satisfied"));
      const show = (...keys: string[]) => act(async () => root.render(
        <QueryClientProvider client={client}>
          {keys.map(key => <Thumbnail key={key} asset={rawFirst} large onFullReady={full} />)}
        </QueryClientProvider>,
      ));
      const loadPending = () => act(async () => {
        container.querySelector(".thumbnail__pending-image")!.dispatchEvent(new Event("load"));
      });
      const visible = () => container.querySelector("img:not(.thumbnail__pending-image)")?.getAttribute("src");
      await show("one");
      const signal: AbortSignal = apiMocks.generatedPreview.mock.calls[0][2];
      await loadPending();
      expect(visible()).toBe("https://media/interim");
      await show("one", "two");
      await show("two");
      expect(signal.aborted).toBe(false);
      expect(apiMocks.generatedPreview).toHaveBeenCalledOnce();
      expect(full).not.toHaveBeenCalled();
      await show();
      expect(signal.aborted).toBe(true);
      if (outcome === "satisfied") publish(2, "satisfied");
      if (outcome === "error") acceptImageProjection({ ...projection, stateRevision: 2, status: "error", error: "failed" });
      await show("return");
      expect(apiMocks.generatedPreview).toHaveBeenCalledTimes(outcome === "cancelled" ? 2 : 1);
      if (outcome === "cancelled") expect(visible()).toBe("https://media/interim");
      if (outcome !== "error") await loadPending();
      expect(visible()).toBe(outcome === "error" ? "https://media/interim" : "https://media/satisfied");
      expect(full).toHaveBeenCalledTimes(outcome === "error" ? 0 : 1);
    },
  );

  it("aborts a pending Interim upgrade when its TanStack subscriber unmounts", async () => {
    apiMocks.tauri = true;
    const signals: AbortSignal[] = [];
    apiMocks.generatedPreview.mockImplementation((
      requested: AssetSummary,
      _level: string,
      signal: AbortSignal,
    ) => {
      signals.push(signal);
      if (requested.id === asset.id) {
        acceptImageProjection({
          path: requested.path,
          sourceRevision: "source-1",
          stateRevision: 2,
          validAt: 1,
          status: "ready",
          level: "thumbnail",
          result: {
            path: url,
            width: 160,
            height: 120,
            kind: "embedded",
            renderLevel: "thumbnail",
            satisfaction: "interim",
            resource: {
              resourceId: "resource-interim",
              url: "oxy-media://localhost/resource/resource-interim",
              mediaType: "image/jpeg",
            },
          },
        });
      }
      return new Promise((_resolve, reject) => {
        signal.addEventListener("abort", () => reject(signal.reason), { once: true });
      });
    });

    await render("visible");
    expect(signals.some((signal) => !signal.aborted)).toBe(true);
    await render("visible", { ...asset, id: "b", path: "/photos/b.hif" });

    expect(signals.filter((_, index) => index === 0 || index === 1)
      .some((signal) => signal.aborted)).toBe(true);
  });

  it("never carries the retained image over to another asset", async () => {
    markBrowserImageReady(url, { width: 160, height: 120 });
    await render("loupe");
    clearBrowserImageResources();
    await render("visible", { ...asset, id: "b", path: "/photos/b.hif" });
    expect(container.querySelector("img")).toBeNull();
    expect(container.querySelector(".thumbnail__fallback")).not.toBeNull();
  });
});

it("requests a cancellable cross-folder HEIF preview for history instead of opening a Loupe tile session", async () => {
  apiMocks.tauri = true;
  await act(async () => root.render(<QueryClientProvider client={client}><Thumbnail asset={asset} large crossFolder /></QueryClientProvider>));
  const request = apiMocks.generatedPreview.mock.calls[0];
  expect(request[1]).toBe('preview');
  expect(request[3]).toBe('loupe');
  expect(request[5]).toBe(true);
  expect(request[2].aborted).toBe(false);
  await act(async () => root.render(null));
  expect(request[2].aborted).toBe(true);
});
