import { afterEach, describe, expect, it, vi } from "vitest";
import type { AssetSummary, ImageProjection } from "@/types";
import { isAssetDragActive } from "@/lib/assets/assetDragSession";
import { activatePerfProbe, perfSnapshot, trackZoomSelection } from "@/lib/diagnostics/perfProbe";

const mocks = vi.hoisted(() => ({
  invoke: vi.fn(),
  listen: vi.fn(),
  beginPreviewDebug: vi.fn(() => undefined),
}));

vi.mock("@tauri-apps/api/core", () => ({
  convertFileSrc: (path: string) => `asset://${path}`,
  invoke: mocks.invoke,
}));

vi.mock("@tauri-apps/api/event", () => ({
  listen: mocks.listen,
}));

vi.mock("@tauri-apps/plugin-dialog", () => ({
  open: vi.fn(),
}));

vi.mock("@/lib/diagnostics/previewDebug", () => ({
  beginPreviewDebug: mocks.beginPreviewDebug,
}));

import {
  deletePaths, generatedPreview, preloadAssetThumbnail, heifTileUrl, onLibraryDirectoryIndexFailed, watchInputConfig, editInputConfig,
  listAssets, releaseMediaResource, renewMediaResource, retrySearchIndex, searchDirectories, startAssetDrag, startHeifFull,
} from "./api";
import {
  acceptImageProjection,
  clearImageProjections,
  getImageProjection,
} from "@/lib/projection/imageProjection";
import { mediaProtocolUrl } from "@/lib/media/mediaProtocolUrl";
import { markBrowserImageReady } from "@/lib/cache/browserImageCache";
import { predecodeFullImage } from "@/lib/preview/fullPredecode";
import { browserImageWorkerCount, browserPreloadQueue } from "@/lib/preview/previewQueue";

const asset: AssetSummary = {
  id: "raw-1",
  path: "C:\\photos\\raw-1.ARW",
  name: "raw-1.ARW",
  extension: "arw",
  kind: "raw",
  sizeBytes: 1,
  modifiedAtMs: 1,
  hasSidecar: false,
};

describe("live shortcuts", () => {
  afterEach(() => {
    mocks.invoke.mockReset();
    mocks.listen.mockReset();
    vi.unstubAllGlobals();
  });

  it("requests the current profile editor without accepting a path from the WebView", async () => {
    vi.stubGlobal("window", {});
    await expect(editInputConfig()).rejects.toThrow("desktop app");
    expect(mocks.invoke).not.toHaveBeenCalled();
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    await editInputConfig();
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("edit_input_config");
  });

  it("keeps the newer config when the initial read completes after a save", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const off = vi.fn();
    const apply = vi.fn();
    let resolveInitial!: (value: unknown) => void;
    const initial = new Promise(resolve => { resolveInitial = resolve; });
    const newer = { path: "input.toml", bindings: [], issues: ["input.toml:2:5: unknown command"] };
    mocks.listen.mockResolvedValue(off);
    mocks.invoke.mockReturnValueOnce(initial).mockResolvedValueOnce(newer);
    const watching = watchInputConfig(apply);
    await vi.waitFor(() => expect(mocks.invoke).toHaveBeenCalledWith("get_input_config"));
    const [name, refresh] = mocks.listen.mock.calls[0];
    expect(name).toBe("input-config-changed");
    await refresh();
    resolveInitial({ ...newer, issues: [] });
    const stop = await watching;
    expect(apply).toHaveBeenCalledExactlyOnceWith(newer);
    stop();
    expect(off).toHaveBeenCalledOnce();
  });
});

describe("folder search", () => {
  afterEach(() => {
    mocks.invoke.mockReset();
    mocks.listen.mockReset();
    vi.unstubAllGlobals();
  });

  it("keeps filename and path matching inside the selected search scope", async () => {
    vi.stubGlobal("window", {});
    const root = "/demo/Field Notes";
    const query = { sort: "name", direction: "ascending", pageSize: 250, search: " COast/ " } as const;
    expect((await listAssets("demo", root, query)).total).toBe(0);
    const trips = await listAssets("demo", root + "/Trips", { ...query, searchScope: "subtree" });
    expect(trips.total).toBeGreaterThan(0);
    expect((await listAssets("demo", root + "/Portraits", { ...query, searchScope: "subtree" })).total).toBe(0);
    expect((await listAssets("demo", root + "/Portraits", { ...query, searchScope: "root" })).items).toEqual(trips.items);
    const text = { ...query, searchScope: "root", search: "tain-a", minimumRating: 1 } as const;
    expect((await listAssets("demo", root, text)).items.map(a => a.name)).toEqual(["mountain-air.NEF"]);
  });

  it("returns complete nested and empty results in the demo", async () => {
    vi.stubGlobal("window", {});
    expect(await searchDirectories("demo", " coast ")).toMatchObject({
      status: "complete", error: null,
      matches: [{ directory: { name: "Coast" }, ancestors: [{ name: "Trips" }] }],
    });
    expect(await searchDirectories("demo", "  ")).toEqual({ status: "complete", error: null, matches: [] });
  });

  it("subscribes to index failures separately from completion", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const callback = vi.fn();
    await onLibraryDirectoryIndexFailed(callback);
    const [name, dispatch] = mocks.listen.mock.calls[0];
    expect(name).toBe("library-directory-index-failed");
    const payload = { rootPath: "/photos", assetCount: 3, directoryCount: 2 };
    dispatch({ payload });
    expect(callback).toHaveBeenCalledExactlyOnceWith(payload);
  });

  it("retries the index by session without a directory refresh", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    await retrySearchIndex("folder-7");
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("retry_search_index", { sessionId: "folder-7" });
  });
});

describe("native file drag", () => {
  afterEach(() => {
    mocks.invoke.mockReset();
    vi.unstubAllGlobals();
  });

  it("passes only original paths to the desktop command", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const paths = ["/photos/照片 one.HIF", "/photos/two.NEF"];
    await startAssetDrag(paths);
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("start_asset_drag", { paths, previewPath: paths[0] });
    expect(isAssetDragActive()).toBe(false);
  });

  it("rejects local file drag in the browser demo", async () => {
    vi.stubGlobal("window", {});
    await expect(startAssetDrag(["/photos/one.jpg"])).rejects.toThrow("desktop app");
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it("holds the outbound fence until native completion and uses the grabbed photo for feedback", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let complete!: () => void;
    mocks.invoke.mockImplementation(() => new Promise<void>((resolve) => { complete = resolve; }));
    const paths = ["/photos/first.HIF", "/photos/grabbed.NEF"];
    const dragging = startAssetDrag(paths, paths[1]);
    try {
      expect(isAssetDragActive()).toBe(true);
      expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("start_asset_drag", { paths, previewPath: paths[1] });
      await expect(startAssetDrag(paths)).rejects.toThrow("already active");
      expect(isAssetDragActive()).toBe(true);
    } finally {
      complete();
      await dragging;
    }
    expect(isAssetDragActive()).toBe(false);
  });

  it("releases the outbound fence on native failure so future drags can proceed", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockRejectedValueOnce(new Error("native failure"));
    await expect(startAssetDrag(["/photos/first.HIF"])).rejects.toThrow("native failure");
    expect(isAssetDragActive()).toBe(false);
    await startAssetDrag(["/photos/first.HIF"]);
    expect(isAssetDragActive()).toBe(false);
  });
});

function thumbnailProjection(resourceId: string, revision = 1): ImageProjection {
  return {
    path: asset.path, sourceRevision: `source-${revision}`, stateRevision: revision,
    validAt: revision, status: "ready", level: "thumbnail",
    result: {
      path: "C:\\cache\\thumbnail.jpg", width: 160, height: 120, kind: "embedded", renderLevel: "thumbnail",
      resource: { resourceId, url: `oxy-media://localhost/resource/${resourceId}`, mediaType: "image/jpeg" },
      satisfaction: "satisfied",
    },
  };
}

describe("generated preview cancellation", () => {
  afterEach(() => {
    clearImageProjections();
    mocks.invoke.mockReset();
    mocks.listen.mockReset();
    mocks.beginPreviewDebug.mockClear();
    vi.unstubAllGlobals();
  });

  it.each(["source", "validity", "persistence"])(
    "checks a late Full preload command against the published source with the same ID (%s)", async state => {
      vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
      const response = thumbnailProjection("late-" + state);
      response.level = "full";
      response.result!.renderLevel = "full";
      const resource = response.result!.resource!;
      mocks.invoke.mockImplementation(async command => command === "get_preview" ? response : true);
      const pending = predecodeFullImage(asset, new AbortController().signal);
      acceptImageProjection({ ...response, stateRevision: 2,
        sourceRevision: state === "source" ? "new" : response.sourceRevision,
        validAt: state === "validity" ? 2 : response.validAt });
      const shared = state !== "validity";
      markBrowserImageReady(mediaProtocolUrl(resource.url), response.result!, {} as HTMLImageElement,
        shared ? resource.resourceId : undefined);
      await pending;
      if (state === "persistence") await predecodeFullImage(asset, new AbortController().signal);
      const expected = ["get_preview"];
      if (state === "persistence") expected.push("renew_media_resource");
      if (!shared) expected.push("release_media_resource");
      expect(mocks.invoke.mock.calls.map(([command]) => command)).toEqual(expected);
      await expect(generatedPreview(asset, "full", undefined, "loupe")).resolves.toMatchObject({ resource });
    },
  );

  it("keeps the submitting zoom selection on a late Interim and its cancelled upgrade", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    activatePerfProbe();
    const start = perfSnapshot().length;
    const interim = thumbnailProjection("zoom-interim", 42);
    interim.level = "full";
    interim.result!.satisfaction = "interim";
    mocks.invoke.mockResolvedValueOnce(interim).mockResolvedValue(true);
    const replay = new AbortController();
    const request = new AbortController();
    let stop = trackZoomSelection(asset, 1, replay.signal);
    try {
      const pending = generatedPreview(asset, "full", request.signal, "loupe");
      const { requestId } = mocks.invoke.mock.calls[0][1];
      stop = trackZoomSelection({ ...asset, path: "other" }, 2, replay.signal);
      await pending;
      stop = trackZoomSelection(asset, 3, replay.signal);
      request.abort();
      const marks = perfSnapshot().slice(start);
      expect(marks).toMatchObject([
        { name: "preview:queued", detail: { selection: 1, requestId } },
        { name: "preview:result", detail: { selection: 1, requestId, validAt: 42, satisfaction: "interim" } },
        { name: "preview:cancel", detail: { selection: 1, requestId } },
      ]);
      expect(JSON.stringify(marks)).not.toContain("photos");
    } finally {
      stop?.();
    }
  });

  it("excludes unrelated sources, preloads, history and stopped replays from Full attribution", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    activatePerfProbe();
    const start = perfSnapshot().length;
    mocks.invoke.mockImplementation(async (cmd: string) => cmd === "get_preview" ? new Promise(() => {}) : true);
    const replay = new AbortController();
    const request = new AbortController();
    const stop = trackZoomSelection(asset, 1, replay.signal);
    try {
      const pending = [
        generatedPreview({ ...asset, path: "other" }, "full", request.signal, "loupe"),
        generatedPreview({ ...asset, modifiedAtMs: 2 }, "full", request.signal, "loupe"),
        generatedPreview(asset, "full", request.signal, "preload"),
        generatedPreview(asset, "full", request.signal, "loupe", 0, true),
      ];
      replay.abort();
      pending.push(generatedPreview(asset, "full", request.signal, "loupe"));
      request.abort();
      await Promise.allSettled(pending);
      const marks = perfSnapshot().slice(start);
      expect(marks.map(mark => mark.name)).toEqual(Array(5).fill("preview:queued"));
      for (const mark of marks) expect(mark.detail).not.toHaveProperty("selection");
    } finally {
      stop?.();
    }
  });

  it("skips further IPC only for a definitively expired immutable resource ID", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValueOnce(false).mockResolvedValue(true);
    expect(await renewMediaResource("gone")).toBe(false);
    await releaseMediaResource("gone");
    expect(await renewMediaResource("gone")).toBe(false);
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("renew_media_resource", { resourceId: "gone" });

    expect(await renewMediaResource("replacement")).toBe(true);
    await releaseMediaResource("replacement");
    // Releasing a live registration leaves it eligible for renewal until eviction.
    expect(await renewMediaResource("replacement")).toBe(true);
    await releaseMediaResource("replacement");
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "release_media_resource")).toHaveLength(2);
  });

  it("falls back to native cleanup when the expiry history fills", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue(false);
    for (let i = 0; i <= 128; i++) await renewMediaResource(`evicted-${i}`);
    mocks.invoke.mockClear();
    await releaseMediaResource("evicted-0");
    await releaseMediaResource("evicted-1");
    await releaseMediaResource("evicted-128");
    expect(mocks.invoke).toHaveBeenCalledExactlyOnceWith("release_media_resource", { resourceId: "evicted-0" });
  });

  it("keeps cleanup and retry after an uncertain renewal", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockRejectedValueOnce(new Error("offline")).mockResolvedValue(true);
    await expect(renewMediaResource("uncertain")).rejects.toThrow("offline");
    await releaseMediaResource("uncertain");
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "uncertain" });
    expect(await renewMediaResource("uncertain")).toBe(true);
  });

  it("releases a queued thumbnail lease without waiting for a free browser slot", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockImplementation(async (command: string) =>
      command === "get_preview" ? thumbnailProjection("queued") : true);
    let release!: () => void;
    const held = new Promise<void>(resolve => { release = resolve; });
    const occupied = Array.from({ length: browserImageWorkerCount },
      () => browserPreloadQueue.enqueue(1, undefined, () => held));
    const controller = new AbortController();
    const task = preloadAssetThumbnail(asset, controller.signal).catch(error => error);
    try {
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(mocks.invoke).toHaveBeenCalledWith("get_preview", expect.anything());
      controller.abort();
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "queued" });
      expect(mocks.invoke).not.toHaveBeenCalledWith("renew_media_resource", expect.anything());
    } finally {
      release();
      await Promise.all(occupied);
    }
    await expect(task).resolves.toMatchObject({ name: "AbortError" });
  });

  it("shares a running transfer, its slot and native lease until the last reader leaves", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockImplementation(async (command: string) =>
      command === "get_preview" ? thumbnailProjection("reading") : true);
    const fetcher = vi.fn((_url: string, { signal }: { signal: AbortSignal }) =>
      new Promise((_resolve, reject) => {
        signal.addEventListener("abort", () => reject(signal.reason), { once: true });
      }));
    vi.stubGlobal("fetch", fetcher);
    const loupe = new AbortController();
    const background = new AbortController();
    const first = preloadAssetThumbnail(asset, loupe.signal, "loupe").catch(error => error);
    await new Promise(resolve => setTimeout(resolve, 0));
    const second = preloadAssetThumbnail(asset, background.signal).catch(error => error);
    let unblock!: () => void;
    const held = new Promise<void>(resolve => { unblock = resolve; });
    const next = vi.fn(() => held);
    const probes = Array.from({ length: browserImageWorkerCount }, () =>
      browserPreloadQueue.enqueue(0, undefined, next));
    try {
      loupe.abort();
      await new Promise(resolve => setTimeout(resolve, 0));
      expect(mocks.invoke.mock.calls.filter(([name]) => name === "get_preview")).toHaveLength(1);
      expect(mocks.invoke.mock.calls.filter(([name]) => name === "renew_media_resource")).toHaveLength(1);
      expect(mocks.invoke).not.toHaveBeenCalledWith("release_media_resource", expect.anything());
      expect(fetcher).toHaveBeenCalledOnce();
      expect(next).toHaveBeenCalledTimes(browserImageWorkerCount - 1);
      expect(fetcher.mock.calls[0][1].signal.aborted).toBe(false);
      await expect(first).resolves.toMatchObject({ name: "AbortError" });
    } finally {
      background.abort();
      unblock();
      await Promise.all([first, second, ...probes]);
    }
    await expect(second).resolves.toMatchObject({ name: "AbortError" });
    expect(fetcher.mock.calls[0][1].signal.aborted).toBe(true);
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "reading" });
  });

  it("never fetches a thumbnail replaced during media lease renewal", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const fetcher = vi.fn().mockRejectedValue(new Error("stale fetch"));
    vi.stubGlobal("fetch", fetcher);
    mocks.invoke.mockImplementation(async (command: string) => {
      if (command === "get_preview") return thumbnailProjection("old");
      if (command === "renew_media_resource") acceptImageProjection(thumbnailProjection("new", 2));
      return true;
    });
    await preloadAssetThumbnail(asset);
    expect(fetcher).not.toHaveBeenCalled();
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "old" });
  });

  it("does not dispatch a thumbnail abandoned in the same turn", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockImplementation((command: string) => {
      if (command === "get_preview") return new Promise(() => undefined);
      if (command === "cancel_preview_request") return Promise.resolve(true);
      return Promise.reject(new Error(`unexpected command ${command}`));
    });
    const controller = new AbortController();
    const request = generatedPreview(asset, "thumbnail", controller.signal, "visible", 0);

    controller.abort();

    await expect(request).rejects.toMatchObject({ name: "AbortError" });
    expect(mocks.invoke).not.toHaveBeenCalled();
  });

  it("dispatches a viewport burst by strongest live subscriber and rank before overscan", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const paths: string[] = [];
    mocks.invoke.mockImplementation(async (command, { path }) => {
      if (command !== "get_preview") return true;
      paths.push(path);
      return { ...thumbnailProjection(String(paths.length)), path };
    });
    const request = (id: string, priority: "nearby" | "visible" | "loupe" | "preload", rank = 0) =>
      generatedPreview({ ...asset, id, path: id }, "thumbnail", undefined, priority, rank);
    const burst = [
      request("left", "nearby"), request("warm", "preload"), request("last", "visible", 8),
      request("first", "nearby"), request("selected", "loupe", 20), request("first", "visible", 1),
      request("right", "nearby"),
    ];
    await Promise.resolve();
    expect(paths).toEqual(["selected", "first", "last", "left", "right", "warm"]);
    await Promise.all(burst);
  });

  it("allows a replacement after dispatch skipped a thumbnail with no subscribers", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue(thumbnailProjection("rejoined"));
    const controller = new AbortController();
    const old = generatedPreview(asset, "thumbnail", controller.signal);
    // Dispatch observes no subscribers. Rejoin before the abort cleanup microtask.
    const next = Promise.resolve().then(() => generatedPreview(asset, "thumbnail"));
    controller.abort();
    await expect(old).rejects.toMatchObject({ name: "AbortError" });
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "get_preview")).toHaveLength(1);
    await expect(next).resolves.toMatchObject({ resource: { resourceId: "rejoined" } });
  });

  it("shares component and preloader requests while cancelling only the departing consumer", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolve!: (projection: ImageProjection) => void;
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => { resolve = done; }) : Promise.resolve(true));
    const preloader = new AbortController();
    const thumbnail = new AbortController();
    const nearby = generatedPreview(asset, "thumbnail", preloader.signal, "nearby", 12);
    const visible = generatedPreview(asset, "thumbnail", thumbnail.signal, "visible", 2);
    await Promise.resolve();
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "get_preview")).toHaveLength(1);
    expect(mocks.invoke).toHaveBeenCalledWith("get_preview", expect.objectContaining({ priority: "visible", rank: 2 }));
    preloader.abort();
    await expect(nearby).rejects.toMatchObject({ name: "AbortError" });
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_preview_request", expect.anything());
    resolve(thumbnailProjection("shared"));
    await expect(visible).resolves.toMatchObject({ resource: { resourceId: "shared" } });
    thumbnail.abort();
    await Promise.resolve();
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_preview_request", expect.anything());
    expect(mocks.invoke).not.toHaveBeenCalledWith("release_media_resource", { resourceId: "shared" });
  });

  it("demotes only in-flight thumbnails left with a background subscriber", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolve!: (projection: ImageProjection) => void;
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => { resolve = done; }) : Promise.resolve(true));
    const tile = new AbortController();
    const visible = generatedPreview(asset, "thumbnail", tile.signal, "visible", 2);
    const warm = generatedPreview(asset, "thumbnail", undefined, "preload", 0);
    const changes = () => mocks.invoke.mock.calls.filter(([name]) => name === "reconcile_preview_schedule")
      .map(([, args]) => args);
    await Promise.resolve();
    expect(changes()).toHaveLength(0);
    tile.abort();
    await expect(visible).rejects.toMatchObject({ name: "AbortError" });
    const intent = { path: asset.path, level: "thumbnail", priority: "preload", rank: 0 };
    expect(changes()).toMatchObject([{ intents: [intent] }]);
    const back = new AbortController();
    const rejoined = generatedPreview(asset, "thumbnail", back.signal, "visible", 0);
    expect(changes()).toMatchObject([{ intents: [intent] }, { intents: [] }]);
    back.abort();
    await expect(rejoined).rejects.toMatchObject({ name: "AbortError" });
    resolve(thumbnailProjection("warm"));
    await warm;
    expect(changes()).toMatchObject([{ intents: [intent] }, { intents: [] }, { intents: [intent] }, { intents: [] }]);
    expect(mocks.invoke.mock.calls.filter(([name]) => name === "get_preview")).toHaveLength(1);
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_preview_request", expect.anything());
  });

  it("reuses a dispatched thumbnail across a StrictMode subscription replacement", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolve!: (projection: ImageProjection) => void;
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => { resolve = done; }) : Promise.resolve(true));
    const controller = new AbortController();
    const old = generatedPreview(asset, "thumbnail", controller.signal);
    await Promise.resolve();
    controller.abort();
    const replacement = generatedPreview(asset, "thumbnail");
    await expect(old).rejects.toMatchObject({ name: "AbortError" });
    expect(mocks.invoke.mock.calls.filter(([command]) => command === "get_preview")).toHaveLength(1);
    expect(mocks.invoke).not.toHaveBeenCalledWith("cancel_preview_request", expect.anything());
    resolve(thumbnailProjection("replacement"));
    await expect(replacement).resolves.toMatchObject({ resource: { resourceId: "replacement" } });
  });

  it("does not share a new source revision with an older in-flight thumbnail", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const resolves: Array<(projection: ImageProjection) => void> = [];
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => resolves.push(done)) : Promise.resolve(true));
    const first = generatedPreview(asset, "thumbnail");
    const revised = generatedPreview({ ...asset, modifiedAtMs: 2 }, "thumbnail");
    await Promise.resolve();
    expect(resolves).toHaveLength(2);
    resolves[0](thumbnailProjection("old", 1));
    await first;
    resolves[1](thumbnailProjection("new", 2));
    await expect(revised).resolves.toMatchObject({ resource: { resourceId: "new" } });
  });

  it("invalidates shared requests and rejects late results without replacing the new projection", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const resolves: Array<(projection: ImageProjection) => void> = [];
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => resolves.push(done)) : Promise.resolve(true));
    const old = generatedPreview(asset, "thumbnail");
    await Promise.resolve();
    clearImageProjections();
    const replacement = generatedPreview(asset, "thumbnail");
    await expect(old).rejects.toMatchObject({ name: "AbortError" });
    await Promise.resolve();
    expect(resolves).toHaveLength(2);
    resolves[1](thumbnailProjection("current", 2));
    await replacement;
    resolves[0](thumbnailProjection("invalidated", 1));
    await new Promise((done) => setTimeout(done, 0));
    expect(getImageProjection(asset.path, "thumbnail")
      ?.result?.resource?.resourceId).toBe("current");
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "invalidated" });
  });

  it("releases an unobserved dispatched thumbnail", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise(() => undefined) : Promise.resolve(true));
    const controller = new AbortController();
    const request = generatedPreview(asset, "thumbnail", controller.signal);
    await Promise.resolve();
    controller.abort();
    await expect(request).rejects.toMatchObject({ name: "AbortError" });
    expect(mocks.invoke).toHaveBeenCalledWith("cancel_preview_request", {
      path: asset.path,
      level: "thumbnail",
      requestId: expect.any(String),
    });
  });

  it("releases a resource whose IPC result arrives after cancellation", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolve!: (value: unknown) => void;
    mocks.invoke.mockImplementation((command: string) => command === "get_preview"
      ? new Promise((done) => { resolve = done; }) : Promise.resolve(true));
    const controller = new AbortController();
    const request = generatedPreview(asset, "thumbnail", controller.signal);
    await Promise.resolve();
    controller.abort();
    await expect(request).rejects.toMatchObject({ name: "AbortError" });
    resolve({ result: { resource: { resourceId: "late" } } });
    await new Promise((done) => setTimeout(done, 0));
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "late" });
  });

  it("cancels a pending HEIF artifact request and releases its late result", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    let resolve!: (value: unknown) => void;
    mocks.invoke.mockImplementation((command: string) => command === "start_heif_full"
      ? new Promise((done) => { resolve = done; }) : Promise.resolve(true));
    const controller = new AbortController();
    const request = startHeifFull(asset.path, 5, false, controller.signal);
    const requestId = mocks.invoke.mock.calls.find(([command]) => command === "start_heif_full")![1].requestId;
    controller.abort();
    expect(mocks.invoke).toHaveBeenCalledWith("cancel_preview_request", { path: asset.path, level: "full", requestId });
    resolve({ delivery: "artifact", projection: { result: { resource: { resourceId: "late-full" } } } });
    await expect(request).rejects.toMatchObject({ name: "AbortError" });
    await new Promise((done) => setTimeout(done, 0));
    expect(mocks.invoke).toHaveBeenCalledWith("release_media_resource", { resourceId: "late-full" });
  });

  it("uses a registered media resource before its managed path exists", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue({
      path: asset.path,
      sourceRevision: "revision",
      stateRevision: 1,
      validAt: 1,
      status: "ready",
      level: "thumbnail",
      result: {
        path: "C:\\cache\\pending.jpg",
        width: 160,
        height: 120,
        kind: "embedded",
        renderLevel: "thumbnail",
        resource: {
          resourceId: "resource-1",
          url: "oxy-media://localhost/resource/resource-1",
          mediaType: "image/jpeg",
        },
        satisfaction: "satisfied",
        persistence: "pending",
      },
    });

    await expect(generatedPreview(asset, "thumbnail")).resolves.toMatchObject({
      url: "oxy-media://localhost/resource/resource-1",
      persistence: "pending",
    });
  });

  it("settles a displayable Interim preview without hiding it behind its upgrade", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue({
      path: asset.path,
      sourceRevision: "interim-revision",
      stateRevision: 1,
      validAt: 1,
      status: "ready",
      level: "preview",
      result: {
        path: "C:\\cache\\interim.jpg",
        width: 160,
        height: 120,
        kind: "embedded",
        renderLevel: "preview",
        resource: {
          resourceId: "resource-interim",
          url: "oxy-media://localhost/resource/resource-interim",
          mediaType: "image/jpeg",
        },
        satisfaction: "interim",
        persistence: "pending",
      },
    });
    const controller = new AbortController();

    await expect(generatedPreview(asset, "preview", controller.signal)).resolves.toMatchObject({
      satisfaction: "interim",
      url: "oxy-media://localhost/resource/resource-interim",
    });
    expect(mocks.invoke).not.toHaveBeenCalledWith(
      "cancel_preview_request",
      expect.anything(),
    );
    controller.abort();
    expect(mocks.invoke).toHaveBeenCalledWith("cancel_preview_request", expect.objectContaining({
      path: asset.path, level: "preview",
    }));
  });

  it("retains Interim pixels when native publishes a terminal upgrade failure", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockImplementation((command: string) => {
      if (command === "cancel_preview_request") return Promise.resolve(true);
      if (command === "get_preview") {
        return Promise.resolve({
          path: asset.path,
          sourceRevision: "upgrade-failure-revision",
          stateRevision: 1,
          validAt: 1,
          status: "ready",
          level: "preview",
          result: {
            path: "C:\\cache\\interim.jpg",
            width: 160,
            height: 120,
            kind: "embedded",
            renderLevel: "preview",
            resource: {
              resourceId: "resource-interim-failure",
              url: "oxy-media://localhost/resource/resource-interim-failure",
              mediaType: "image/jpeg",
            },
            satisfaction: "interim",
            persistence: "pending",
          },
        });
      }
      return Promise.reject(new Error(`unexpected command ${command}`));
    });
    const controller = new AbortController();
    await expect(generatedPreview(asset, "preview", controller.signal)).resolves.toMatchObject({
      satisfaction: "interim",
    });

    acceptImageProjection({
      path: asset.path,
      sourceRevision: "upgrade-failure-revision",
      stateRevision: 2,
      validAt: 1,
      status: "error",
      level: "preview",
      error: "decoder failed",
    });

    expect(getImageProjection(asset.path, "preview")).toMatchObject({
      status: "error",
      error: "decoder failed",
      result: {
        satisfaction: "interim",
        resource: { resourceId: "resource-interim-failure" },
      },
    });
  });

  it("settles an undersized Interim thumbnail because it has no upgrade phase", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue({
      path: asset.path,
      sourceRevision: "thumbnail-interim-revision",
      stateRevision: 1,
      validAt: 1,
      status: "ready",
      level: "thumbnail",
      result: {
        path: "C:\\cache\\thumbnail-interim.jpg",
        width: 160,
        height: 120,
        kind: "embedded",
        renderLevel: "thumbnail",
        resource: {
          resourceId: "resource-thumbnail-interim",
          url: "oxy-media://localhost/resource/resource-thumbnail-interim",
          mediaType: "image/jpeg",
        },
        satisfaction: "interim",
        persistence: "pending",
      },
    });
    const controller = new AbortController();

    await expect(generatedPreview(asset, "thumbnail", controller.signal)).resolves.toMatchObject({
      satisfaction: "interim",
      url: "oxy-media://localhost/resource/resource-thumbnail-interim",
    });
    controller.abort();
    await Promise.resolve();
    expect(mocks.invoke).not.toHaveBeenCalledWith(
      "cancel_preview_request",
      expect.anything(),
    );
  });

  it("does not leave a debug WAIT entry for an already-cancelled request", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    const controller = new AbortController();
    controller.abort();

    await expect(generatedPreview(asset, "thumbnail", controller.signal))
      .rejects.toMatchObject({ name: "AbortError" });

    expect(mocks.beginPreviewDebug).not.toHaveBeenCalled();
    expect(mocks.invoke).not.toHaveBeenCalled();
  });
});

describe("file deletion", () => {
  afterEach(() => {
    mocks.invoke.mockReset();
    vi.unstubAllGlobals();
  });

  it.each([
    ["trash", "trash"],
    ["permanent", "deletePermanently"],
  ] as const)("maps %s mode to the native %s operation", async (mode, type) => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue(undefined);

    await deletePaths([asset.path], mode);

    expect(mocks.invoke).toHaveBeenCalledWith("execute_file_operation", {
      operation: { type, paths: [asset.path] },
    });
  });
});

describe("media protocol URL normalization", () => {
  afterEach(() => vi.unstubAllGlobals());

  it("uses the WebView2 HTTP form for resources and tiles on Windows", () => {
    vi.stubGlobal("navigator", { userAgent: "Windows" });
    const controlled = "oxy-media://localhost/resource/resource-1";

    expect(mediaProtocolUrl(controlled)).toBe(
      "http://oxy-media.localhost/resource/resource-1",
    );
    expect(heifTileUrl("oxy-media://localhost/tile/session/1/0/0")).toBe(
      "http://oxy-media.localhost/tile/session/1/0/0",
    );
  });

  it("leaves the custom scheme unchanged outside Windows", () => {
    vi.stubGlobal("navigator", { userAgent: "Macintosh" });
    expect(mediaProtocolUrl("oxy-media://localhost/resource/resource-1")).toBe(
      "oxy-media://localhost/resource/resource-1",
    );
  });
});

describe("HEIF full delivery", () => {
  afterEach(() => {
    mocks.invoke.mockReset();
    vi.unstubAllGlobals();
  });

  it("uses the controlled resource URL selected by Rust for a full artifact", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue({
      delivery: "artifact",
      projection: {
        path: asset.path,
        sourceRevision: "source-1",
        stateRevision: 1,
        validAt: 1,
        status: "ready",
        level: "full",
        result: {
          path: "/cache/full.jpg",
          width: 7008,
          height: 4672,
          kind: "decoded",
          renderLevel: "full",
          resource: {
            resourceId: "full-resource",
            url: "oxy-media://localhost/resource/full-resource",
            mediaType: "image/jpeg",
          },
        },
      },
    });

    const presentation = await startHeifFull(asset.path, 7, false);

    expect(presentation.delivery).toBe("artifact");
    if (presentation.delivery === "artifact") {
      expect(presentation.result.url).toBe(
        "oxy-media://localhost/resource/full-resource",
      );
    }
    expect(mocks.invoke).toHaveBeenCalledWith("start_heif_full", {
      requestId: expect.any(String),
      path: asset.path,
      generation: 7,
      displaySharpening: false,
      priority: "loupe",
    });
  });

  it("passes through a Rust-selected tile session", async () => {
    vi.stubGlobal("window", { __TAURI_INTERNALS__: {} });
    mocks.invoke.mockResolvedValue({
      delivery: "tiles",
      session: {
        id: "heif-1",
        generation: 8,
        width: 7008,
        height: 4672,
        tileSize: 512,
        expectedTiles: 140,
        backend: "appleImageIo",
        acceleration: "unknown",
        status: "decoding",
      },
    });

    await expect(startHeifFull(asset.path, 8, true)).resolves.toMatchObject({
      delivery: "tiles",
      session: { id: "heif-1" },
    });
  });
});
