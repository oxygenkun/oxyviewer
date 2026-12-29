// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { openGalleryVideo, closeVideo, updateVideo, listAssets, listLibraryRoots, preloadAssetThumbnail, requestMetadata, retrySearchIndex, setMediaSelection } from "@/lib/api";
import { filterAndSortAssets } from "@/lib/assets/assetFiltering";
import { saveFolderOnboarding } from "@/lib/browse/workspacePersistence";
import type { RawPreviewStatus } from "@/lib/media/rawPreview";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";

const rawRenderer = vi.hoisted(() => ({ report: undefined as ((status: RawPreviewStatus) => void) | undefined }));
vi.mock("@/lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/api")>(),
  openGalleryVideo: vi.fn(),
  closeVideo: vi.fn(async () => undefined),
  updateVideo: vi.fn(),
  listAssets: vi.fn(),
  setMediaSelection: vi.fn(async () => undefined),
  listLibraryRoots: vi.fn(),
  retrySearchIndex: vi.fn(async () => undefined),
  requestMetadata: vi.fn(async () => []),
  preloadAssetThumbnail: vi.fn(async () => undefined),
}));
vi.mock("@/components/browsing/Thumbnail", () => ({
  Thumbnail: ({ asset, onRawPreviewStatus }: { asset: AssetSummary; onRawPreviewStatus?: typeof rawRenderer.report }) => {
    if (asset.kind === "raw" && onRawPreviewStatus) rawRenderer.report = onRawPreviewStatus;
    return null;
  },
}));

it("shares mixed-format results and metadata filters between Grid and Loupe", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  const directory = "/demo/Field Notes";
  const makeAsset = (name: string, kind: AssetSummary["kind"]): AssetSummary => ({
    id: name, name, path: `${directory}/${name}`, extension: name.split(".")[1],
    kind, sizeBytes: 10, modifiedAtMs: 1, hasSidecar: false, rating: 3,
  });
  const png = makeAsset("image-1.png", "png");
  const jpeg = makeAsset("image-2.jpg", "jpeg");
  const raw = makeAsset("image-3.nef", "raw");
  const assets = [png, jpeg, raw, makeAsset("image-4.heic", "heif"),
    { ...makeAsset("image-5.jpg", "jpeg"), rating: 1 }];
  vi.mocked(listLibraryRoots).mockResolvedValue([directory]);
  vi.mocked(listAssets).mockImplementation(async (_session, _directory, query) => {
    const items = filterAndSortAssets(assets, query);
    return { items, total: items.length };
  });
  saveFolderOnboarding("done");
  const initialState = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "image", minimumRating: 3 });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const flushUpdates = () => act(async () => { await vi.advanceTimersByTimeAsync(20); });
  const statusPath = () => host.querySelector(".statusbar__asset-path");
  const status = () => host.querySelector(".statusbar__preview");
  const expectFilters = () => {
    const formatButtons = [...host.querySelectorAll(".filterbar button")]
      .filter((button) => /^(All|RAW|JPEG|HEIF)$/.test(button.textContent?.trim() ?? ""));
    expect(formatButtons).toHaveLength(0);
    expect(host.querySelector('button[aria-label="3★+"]')?.getAttribute("aria-pressed")).toBe("true");
    expect(host.querySelector(".statusbar")?.textContent).toContain("/ 4 photos");
  };

  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await flushUpdates();
    await flushUpdates();
    const gridButton = host.querySelector<HTMLButtonElement>('button[aria-label="Grid"]')!;
    const loupeButton = host.querySelector<HTMLButtonElement>('button[aria-label="Loupe"]')!;
    expect(host.querySelector('.toolbar [role="combobox"]')).toBeTruthy();
    expect(host.querySelector(".toolbar")?.textContent).not.toMatch(/Workspace|4 photos/);
    expectFilters();
    expect(statusPath()?.textContent).toBe(directory);
    await act(async () => useWorkspaceStore.getState().select(jpeg.id));
    expect(statusPath()?.textContent).toBe(jpeg.path);
    await act(async () => loupeButton.click());

    expectFilters();
    expect(statusPath()?.textContent).toBe(jpeg.path);
    expect(host.querySelector(".loupe__caption")?.textContent).not.toContain(jpeg.name);
    expect(host.querySelector(".loupe__caption")?.textContent).not.toContain("KB");
    await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", code: "ArrowLeft" })));
    expect(statusPath()?.textContent).toBe(png.path);
    expect(setMediaSelection).toHaveBeenLastCalledWith(png.path);

    await act(async () => useWorkspaceStore.getState().select(raw.id));
    expect(statusPath()?.textContent).toBe(raw.path);
    expect(setMediaSelection).toHaveBeenLastCalledWith(raw.path);
    expect(statusPath()?.nextElementSibling).toBe(status());
    expect(status()?.closest("footer.statusbar")).toBeTruthy();
    expect(status()?.textContent).toBe("Loading preview");
    await act(async () => rawRenderer.report!({ state: "fullReady", width: 6000, height: 4000 }));
    expect(status()?.textContent).toBe("Full RAW ready · 6000 × 4000");
    expect(host.querySelector(".loupe__stage")?.textContent).not.toContain("Full RAW ready");
    await act(async () => rawRenderer.report!({ state: "fullFailed" }));
    expect(status()?.textContent).toBe("Full RAW failed · showing preview");
    await act(async () => useWorkspaceStore.getState().select(jpeg.id));
    expect(statusPath()?.textContent).toBe(jpeg.path);
    expect(status()?.textContent).toBe("");
    await act(async () => useWorkspaceStore.getState().select(raw.id));
    expect(status()?.textContent).toBe("Loading preview");

    await act(async () => gridButton.click());
    expectFilters();
    expect(statusPath()?.textContent).toBe(raw.path);
    expect(status()?.textContent).toBe("");
    const searches = vi.mocked(listAssets).mock.calls.filter(([, , query]) => query.search);
    expect(searches).toHaveLength(1);
    expect(searches[0][2]).toMatchObject({ search: "image", minimumRating: 3 });
    expect(searches[0][2]).not.toHaveProperty("kind");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    useWorkspaceStore.setState(initialState);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it("stops metadata filter pagination on error and retries the failed page", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  const directory = "/demo/Field Notes";
  const asset = (name: string): AssetSummary => ({
    id: name, name, path: `${directory}/${name}`, extension: "hif",
    kind: "heif", sizeBytes: 10, modifiedAtMs: 1, hasSidecar: false,
  });
  const first = asset("first.hif");
  const second = asset("second.hif");
  vi.mocked(listLibraryRoots).mockResolvedValue([directory]);
  vi.mocked(listAssets).mockImplementation(async (_session, _directory, _query, cursor) => cursor
    ? { items: [second], total: 2 }
    : { items: [first], total: 2, nextCursor: 1 });
  const filterCalls: string[][] = [];
  vi.mocked(requestMetadata).mockImplementation(async (paths, priority) => {
    if (priority !== "filter") return [];
    filterCalls.push(paths);
    if (filterCalls.length === 2) throw new Error("metadata unavailable");
    return paths.map((path) => ({
      path, sourceRevision: "source", stateRevision: 1, validAt: 1,
      status: "ready", rating: path === second.path ? 3 : null, colorLabel: null, pickLabel: null,
    }));
  });
  saveFolderOnboarding("done");
  const initialState = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "", minimumRating: 3 });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const flushUpdates = () => act(async () => { await vi.advanceTimersByTimeAsync(20); });
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    for (let frame = 0; frame < 5; frame++) await flushUpdates();
    expect(host.querySelector(".workspace-error")?.textContent).toContain("metadata unavailable");
    expect(filterCalls).toEqual([[first.path], [second.path]]);
    await act(async () => host.querySelector<HTMLButtonElement>(".workspace-error button")!.click());
    await flushUpdates();
    await flushUpdates();
    expect(filterCalls).toEqual([[first.path], [second.path], [second.path]]);
    expect(host.querySelector(".statusbar")?.textContent).toContain("/ 1 photos");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    useWorkspaceStore.setState(initialState);
    vi.mocked(requestMetadata).mockReset();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it.each([
  { tagPresence: "tagged", minimumRating: 3, matches: 1, pages: [32, 250, 250] },
  { tagPresence: "untagged", minimumRating: 3, matches: 0, pages: [32, 32, 250, 250] },
  { tagPresence: "all", minimumRating: 3, matches: 1, pages: [32] },
  { tagPresence: "tagged", minimumRating: undefined, matches: 1, pages: [250, 250, 250] },
] as const)("warms matches before all hidden files for $tagPresence with rating $minimumRating", async ({
  tagPresence, minimumRating, matches, pages,
}) => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  const folder = "/demo/Filtered";
  const photos = ["a", "b", "c"].map((id): AssetSummary => ({
    id, name: id + ".jpg", path: `${folder}/${id}.jpg`, extension: "jpg",
    kind: "jpeg", sizeBytes: 10, modifiedAtMs: 1, hasSidecar: false,
  }));
  const tagged = photos[1];
  const candidates = tagPresence === "all" ? photos : photos.filter(photo => (photo === tagged) === (tagPresence === "tagged"));
  vi.mocked(listLibraryRoots).mockResolvedValue([folder]);
  vi.mocked(listAssets).mockClear().mockImplementation(async (_session, _directory, query, offset) => {
    if (query.tagPresence === "untagged") {
      return offset ? { items: [photos[2]], total: 2 } : { items: [photos[0]], total: 2, nextCursor: 1 };
    }
    if (query.tagPresence === "tagged") return { items: [tagged], total: 1 };
    if (query.tagPresence === "all") return { items: photos, total: 3 };
    return offset ? { items: photos.slice(2), total: 3 } : { items: photos.slice(0, 2), total: 3, nextCursor: 2 };
  });
  vi.mocked(requestMetadata).mockClear().mockImplementation(async (paths, priority) => priority !== "filter" ? [] :
    paths.map(path => ({
      path, sourceRevision: "source", stateRevision: 1, validAt: 1, status: "ready",
      rating: path === tagged.path ? 5 : 1, colorLabel: null, pickLabel: null,
    })));
  vi.mocked(preloadAssetThumbnail).mockClear();
  saveFolderOnboarding("done");
  const original = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "", tagPresence, minimumRating });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    for (let frame = 0; frame < 10; frame++) await act(async () => { await vi.advanceTimersByTimeAsync(100); });
    expect(host.querySelector(".statusbar")?.textContent).toContain(`/ ${matches} photos`);
    expect(vi.mocked(requestMetadata).mock.calls.filter(([, priority]) => priority === "filter").flatMap(([paths]) => paths))
      .toEqual(minimumRating ? candidates.map(photo => photo.path) : []);
    expect(vi.mocked(preloadAssetThumbnail).mock.calls.map(([asset]) => asset.id))
      .toEqual(matches ? ["b", "a", "c"] : ["a", "b", "c"]);
    expect(vi.mocked(listAssets).mock.calls.map(([, , query]) => query.pageSize)).toEqual(pages);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    useWorkspaceStore.setState(original);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it("opens a mixed gallery video once, steps to a photo, and filters videos without marking them", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  const folder = "/demo/Mixed";
  const video: AssetSummary = { id: "v", name: "1.webm", path: folder + "/1.webm", kind: "video",
    extension: "webm", sizeBytes: 42, modifiedAtMs: 100, hasSidecar: false };
  const photo: AssetSummary = { ...video, id: "p", name: "2.jpg", path: folder + "/2.jpg", extension: "jpg", kind: "jpeg" };
  vi.mocked(listLibraryRoots).mockResolvedValue([folder]);
  vi.mocked(listAssets).mockImplementation(async (_session, _directory, query) => {
    const items = filterAndSortAssets([video, photo], query);
    return { items, total: items.length };
  });
  vi.mocked(openGalleryVideo).mockResolvedValue(17);
  vi.mocked(updateVideo).mockResolvedValue({
    lut: { revision: 0, applied: null, requestedId: null, pending: false, issue: null },
    name: video.name, width: 3840, height: 2160, positionMs: 100, durationMs: 4000,
    paused: false, muted: true, hardware: true, hdr: false, ended: false,
    speed: "1", audio: { level: 100, muted: true },
  });
  vi.mocked(requestMetadata).mockResolvedValue([]);
  saveFolderOnboarding("done");
  const original = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "", minimumRating: undefined });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const flush = () => act(async () => { await vi.advanceTimersByTimeAsync(100); });
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await flush();
    await flush();
    expect(openGalleryVideo).not.toHaveBeenCalled();
    await act(async () => useWorkspaceStore.getState().select(video.id));
    await act(async () => useWorkspaceStore.getState().setView("loupe"));
    await flush();
    await flush();
    expect(openGalleryVideo).toHaveBeenCalledOnce();
    expect(openGalleryVideo).toHaveBeenCalledWith(expect.any(String), expect.objectContaining({ id: video.id }));
    expect(host.querySelector(".loupe--video")?.textContent).toContain("3840 × 2160");
    expect(host.querySelector(".video-speed-trigger")?.getAttribute("aria-label")).toBe("Playback speed · 1×");
    const handle = host.querySelector<HTMLElement>(".loupe--gallery-video .resize-handle--filmstrip")!;
    const initialHeight = Number(handle.getAttribute("aria-valuenow"));
    await act(async () => { handle.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowUp", bubbles: true })); });
    expect(useWorkspaceStore.getState().filmstripHeight).toBe(initialHeight + 8);
    expect(openGalleryVideo).toHaveBeenCalledOnce();
    await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", {key:"ArrowRight",code:"ArrowRight"})));
    await flush();
    expect(useWorkspaceStore.getState().activeId).toBe(photo.id);
    expect(closeVideo).toHaveBeenCalledWith(17);
    await act(async () => host.querySelector<HTMLButtonElement>(".video-filter")!.click());
    await flush();
    expect(useWorkspaceStore.getState().view).toBe("grid");
    expect(host.querySelector(".video-filter")?.getAttribute("aria-pressed")).toBe("true");
    expect(vi.mocked(listAssets).mock.calls.some(([, , query]) => query.kind === "video")).toBe(true);
    expect(vi.mocked(requestMetadata).mock.calls.flatMap(([paths]) => paths)).not.toContain(video.path);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    useWorkspaceStore.setState(original);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it("shows index progress instead of a false empty result and keeps partial hits available for retry", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  const directory = "/demo/Field Notes";
  const photo: AssetSummary = { id: "img", name: "coast.jpg", path: directory + "/Trips/coast.jpg",
    extension: "jpg", kind: "jpeg", sizeBytes: 10, modifiedAtMs: 1, hasSidecar: false };
  let status: "indexing" | "failed" | "complete" = "indexing";
  let matches: AssetSummary[] = [];
  vi.mocked(listLibraryRoots).mockResolvedValue([directory]);
  vi.mocked(listAssets).mockImplementation(async (_session, _directory, query) =>
    query.search === "coast" ? { items: matches, total: matches.length, searchStatus: status } : { items: [], total: 0 });
  saveFolderOnboarding("done");
  const original = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "coast", searchScope: "subtree" });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const flush = () => act(async () => { await vi.advanceTimersByTimeAsync(100); });
  const refresh = async () => {
    await act(async () => { await client.invalidateQueries({ queryKey: ["assets"] }); });
    await flush();
  };
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await flush();
    await flush();
    expect(host.querySelector(".workspace-empty")?.textContent).toContain("Matches will appear");
    expect(host.querySelector(".no-results")).toBeNull();
    matches = [photo];
    await refresh();
    expect(host.querySelector(".search-feedback--row")?.textContent).toContain("partial results");
    expect(host.querySelector(".asset-scroll")).toBeTruthy();
    status = "failed";
    await refresh();
    expect(host.querySelector(".asset-scroll")).toBeTruthy();
    expect(host.querySelector(".search-feedback button")?.textContent).toBe("Retry");
    const rootsBefore = vi.mocked(listLibraryRoots).mock.calls.length;
    const renderKey = ["asset-render", photo.id];
    client.setQueryData(renderKey, "retained");
    vi.mocked(retrySearchIndex).mockRejectedValueOnce("Volume unavailable");
    const retry = async () => {
      await act(async () => host.querySelector<HTMLButtonElement>(".search-feedback button")!.click());
      await flush();
    };
    await retry();
    expect(host.querySelector(".search-feedback")?.textContent).toContain("Volume unavailable");
    expect(host.querySelector(".asset-scroll")).toBeTruthy();
    status = "complete";
    matches = [];
    await retry();
    expect(retrySearchIndex).toHaveBeenCalledTimes(2);
    expect(retrySearchIndex).toHaveBeenLastCalledWith(vi.mocked(listAssets).mock.calls.at(-1)![0]);
    expect(listLibraryRoots).toHaveBeenCalledTimes(rootsBefore);
    expect(client.getQueryData(renderKey)).toBe("retained");
    expect(host.querySelector(".search-feedback")).toBeNull();
    expect(host.querySelector(".workspace-empty")?.textContent).toContain("No photos match");
    expect(host.querySelector(".workspace-empty button")?.textContent).toBe("Clear search and tags");
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    useWorkspaceStore.setState(original);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
