// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { reconcilePreviewSchedule } from "@/lib/api";
import { clearFolderThumbnails, discardFolderThumbnail, retainFolderThumbnail } from "@/lib/cache/folderThumbnailCache";
import { AssetBrowser } from "./AssetBrowser";
import { useWorkspaceStore } from "@/store";
import { assetDetailsQueryKey } from "@/lib/preview/preview";
import type { AssetSummary, ViewMode } from "@/types";

interface VirtualOptions {
  count: number;
  estimateSize: (index: number) => number;
  observeElementOffset: (
    instance: { scrollOffset: number; scrollRect: { height: number } },
    callback: (offset: number, scrolling: boolean) => void,
  ) => (offset: number, scrolling: boolean) => void;
}

const virtual = vi.hoisted(() => ({
  options: undefined as unknown as VirtualOptions,
  firstRow: 0,
  direction: null as "forward" | "backward" | null,
  maxRows: Infinity,
  measure: vi.fn(),
  scrollToIndex: vi.fn(),
}));

const api = vi.hoisted(() => ({
  patchMetadata: vi.fn().mockResolvedValue("job"),
  scanBurstGroups: vi.fn(),
  startAssetDrag: vi.fn(),
  isTauri: vi.fn(() => true),
}));
const trashAssets = vi.fn();

vi.mock("@tanstack/react-virtual", () => {
  // Mirror the real hook: the instance is stable while its options change per render.
  const instance = {
    get isScrolling() { return virtual.direction !== null; },
    get scrollDirection() { return virtual.direction; },
    getVirtualItems: () => {
      const { count, estimateSize } = virtual.options;
      const size = estimateSize(0);
      const length = Math.min(virtual.maxRows, count - virtual.firstRow);
      return Array.from({ length }, (_, offset) => {
        const index = virtual.firstRow + offset;
        return { index, key: index, start: index * size, end: (index + 1) * size, size, lane: 0 };
      });
    },
    getTotalSize: () => virtual.options.count * virtual.options.estimateSize(0),
    measure: virtual.measure,
    scrollToIndex: virtual.scrollToIndex,
  };
  return {
    observeElementOffset: (_: unknown, callback: (offset: number, scrolling: boolean) => void) => callback,
    useVirtualizer: (options: VirtualOptions) => {
      virtual.options = options;
      return instance;
    },
  };
});

vi.mock("@/lib/api", async (importOriginal) => {
  const original = await importOriginal<typeof import("@/lib/api")>();
  return {
    ...original,
    requestMetadata: vi.fn(() => Promise.resolve([])),
    patchMetadata: api.patchMetadata,
    scanBurstGroups: api.scanBurstGroups,
    startAssetDrag: api.startAssetDrag,
    isTauri: api.isTauri,
    reconcilePreviewSchedule: vi.fn(() => Promise.resolve(true)),
    releasePreviewSchedule: vi.fn(() => Promise.resolve()),
    upsertPreviewSchedule: vi.fn(() => Promise.resolve()),
    getExternalAppSettings: vi.fn(() => Promise.resolve({ apps: [], defaultAppId: null })),
  };
});

vi.mock("./Thumbnail", () => ({
  Thumbnail: ({ enabled, priority, rank, onContextMenu }: {
    enabled?: boolean; priority?: string; rank?: number; onContextMenu?: React.MouseEventHandler<HTMLSpanElement>;
  }) => (
    <span className="thumbnail" data-enabled={enabled} data-priority={priority} data-rank={rank} onContextMenu={onContextMenu} />
  ),
}));

class ResizeObserverStub {
  observe() {}
  unobserve() {}
  disconnect() {}
}

const asset = (index: number): AssetSummary => ({
  id: `a${index}`,
  path: `/demo/a${index}.jpg`,
  name: `a${index}.jpg`,
  extension: "jpg",
  kind: "jpeg",
  sizeBytes: 1024,
  modifiedAtMs: 1,
  hasSidecar: false,
});

// 24 photos: landscape columns are 4 wide at the default 900px width, portrait 6.
const assets = Array.from({ length: 24 }, (_, index) => asset(index));

let root: Root;
let host: HTMLDivElement;
let client: QueryClient;

const render = async (
  view: ViewMode,
  renderedAssets = assets,
  heldAsset?: AssetSummary,
  isFetchingNextPage = false,
  searchBasePath?: string,
) => {
  await act(async () => root.render(
    <QueryClientProvider client={client}>
      <AssetBrowser
        assets={renderedAssets}
        searchBasePath={searchBasePath}
        heldAsset={heldAsset}
        total={renderedAssets.length}
        hasNextPage={false}
        isFetchingNextPage={isFetchingNextPage}
        fetchNextPage={vi.fn()}
        onTrashAssets={trashAssets}
        onCopyAssetPath={vi.fn()}
        onOpenInFileManager={vi.fn()}
        onOpenExternal={vi.fn()}
        deletionMode="trash"
        view={view}
        t={(key) => key}
      />
    </QueryClientProvider>,
  ));
};

const select = async (id: string) => {
  await act(async () => useWorkspaceStore.getState().select(id));
};

const switchOrientation = async (orientation: "landscape" | "portrait") => {
  await act(async () => useWorkspaceStore.getState().setThumbnailOrientation(orientation));
};

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", ResizeObserverStub);
  virtual.firstRow = 0;
  virtual.direction = null;
  virtual.maxRows = Infinity;
  virtual.measure.mockClear();
  virtual.scrollToIndex.mockClear();
  api.patchMetadata.mockClear();
  api.scanBurstGroups.mockReset();
  api.scanBurstGroups.mockResolvedValue([]);
  api.startAssetDrag.mockReset().mockResolvedValue(undefined);
  api.isTauri.mockReturnValue(true);
  trashAssets.mockReset();
  useWorkspaceStore.getState().resetShortcuts();
  useWorkspaceStore.setState({
    view: "grid",
    inputConfig: undefined,
    thumbnailOrientation: "landscape",
    burstGroupingEnabled: true,
    gridMetadataVisible: true,
    activeId: undefined,
    selectedIds: [],
    settingsOpen: false,
    loupeWheelZoom: useWorkspaceStore.getInitialState().loupeWheelZoom,
  });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

async function pointer(target: HTMLElement, type: string, x: number, options: MouseEventInit = {}) {
  const event = new MouseEvent(type, { bubbles: true, cancelable: true, clientX: x, buttons: 1, ...options });
  Object.defineProperties(event, {
    pointerId: { value: 1 }, isPrimary: { value: true }, pointerType: { value: "mouse" },
  });
  await act(async () => target.dispatchEvent(event));
}

function dragTarget(selector: string): HTMLElement {
  const target = host.querySelector<HTMLElement>(selector)!;
  let captured = false;
  target.setPointerCapture = () => { captured = true; };
  target.hasPointerCapture = () => captured;
  target.releasePointerCapture = () => { captured = false; };
  return target;
}

it("only sends viewport work when changing selection in a 100k folder", async () => {
  vi.useFakeTimers();
  virtual.maxRows = 2;
  useWorkspaceStore.setState({ activeId: "a0", burstGroupingEnabled: false });
  const schedule = vi.mocked(reconcilePreviewSchedule);
  schedule.mockClear();
  await render("grid", Array.from({ length: 100_000 }, (_, i) => asset(i)));
  await act(async () => vi.advanceTimersByTimeAsync(400));
  await select("a2");
  await act(async () => vi.advanceTimersByTimeAsync(400));
  const sizes = schedule.mock.calls.map(([, , intents]) => intents.length);
  expect(sizes.length).toBeGreaterThan(0);
  expect(Math.max(...sizes)).toBeLessThanOrEqual(8);
});

it("releases a cold range once during warm scrolling and restores it on invalidation", async () => {
  vi.useFakeTimers();
  virtual.maxRows = 1;
  useWorkspaceStore.setState({ burstGroupingEnabled: false });
  const schedule = vi.mocked(reconcilePreviewSchedule);
  schedule.mockClear();
  const scroll = async (row: number) => {
    virtual.firstRow = row;
    await render("grid");
    await act(async () => vi.advanceTimersByTimeAsync(60));
  };
  await scroll(0);
  for (const photo of assets.slice(4)) {
    const image = document.createElement("img");
    Object.defineProperties(image, { naturalWidth: { value: 64 }, naturalHeight: { value: 48 } });
    await retainFolderThumbnail(photo, image, undefined, undefined, new Blob());
  }
  for (const row of [1, 2, 3, 4, 5, 4, 3, 2, 1, 2]) await scroll(row);
  const sizes = () => schedule.mock.calls.map(([, , intents]) => intents.length);
  expect(sizes()).toEqual([4, 0]);
  discardFolderThumbnail(assets[4].path);
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(sizes()).toEqual([4, 0]);
  discardFolderThumbnail(assets[8].path);
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(sizes()).toEqual([4, 0, 1]);
  expect(schedule.mock.calls.at(-1)?.[2].map(intent => intent.path)).toContain(assets[8].path);
  await scroll(3);
  clearFolderThumbnails();
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(sizes()).toEqual([4, 0, 1, 0, 4]);
});

it("defers new distant mounts during scroll without cancelling admitted rows on reversal", async () => {
  vi.useFakeTimers();
  const photos = Array.from({ length: 120 }, (_, i) => asset(i));
  virtual.maxRows = 5;
  await render("grid", photos);
  const scroller = host.querySelector<HTMLElement>(".asset-scroll")!;
  Object.defineProperty(scroller, "clientHeight", { value: 388 });
  const enabled = (index: number) => host.querySelector(
    `[data-grid-key="a${index}"] .thumbnail`,
  )?.getAttribute("data-enabled");
  expect(enabled(16)).toBe("true");
  virtual.direction = "forward";
  virtual.firstRow = 10;
  virtual.maxRows = 14;
  scroller.scrollTop = 194 * 16;
  await render("grid", photos);
  expect(enabled(40)).toBe("false"); // distant trailing mount
  expect(enabled(52)).toBe("true"); // reversal margin
  expect(enabled(64)).toBe("true"); // visible
  expect(enabled(92)).toBe("true");
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2].map(item => item.path))
    .toContain(photos[92].path); // entire leading margin
  virtual.direction = "backward";
  scroller.scrollTop = 194 * 15;
  await render("grid", photos);
  expect(enabled(40)).toBe("true");
  expect(enabled(92)).toBe("true");
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2].map(item => item.path))
    .toContain(photos[92].path); // already started
  virtual.firstRow = 0;
  scroller.scrollTop = 194 * 3;
  await render("grid", photos);
  expect(enabled(36)).toBe("false");
  virtual.direction = null;
  await render("grid", photos);
  expect(enabled(36)).toBe("true");
});

it("limits only new mounts after a jump and reprioritizes the leading side on reversal", async () => {
  vi.useFakeTimers();
  const photos = Array.from({ length: 120 }, (_, i) => asset(i));
  useWorkspaceStore.setState({ activeId: "a71", selectedIds: ["a64", "a71"] });
  virtual.maxRows = 2;
  await render("grid", photos);
  const scroller = host.querySelector<HTMLElement>(".asset-scroll")!;
  Object.defineProperty(scroller, "clientHeight", { value: 388 });
  const enabled = (index: number) => host.querySelector(
    `[data-grid-key="a${index}"] .thumbnail`,
  )?.getAttribute("data-enabled");
  const move = async (top: number, ms: number) => {
    const instance = { scrollOffset: scroller.scrollTop, scrollRect: { height: 388 } };
    vi.advanceTimersByTime(ms);
    const observe = virtual.options.observeElementOffset(instance, () => {});
    observe(top, true);
    virtual.direction = top < scroller.scrollTop ? "backward" : "forward";
    scroller.scrollTop = top;
    await render("grid", photos);
    await act(async () => vi.advanceTimersByTimeAsync(60));
    return vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2]
      .filter(item => item.priority === "nearby").map(item => item.path);
  };
  virtual.firstRow = 10;
  virtual.maxRows = 14;
  const jump = await move(194 * 16, 200);
  // Four columns over two visible rows and three permitted rows on each side.
  const scheduled = vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2] ?? [];
  expect(scheduled).toHaveLength(32);
  expect(scheduled.map(({ path }) => path).sort()).toEqual(photos.slice(52, 84).map(item => item.path));
  expect(jump?.[0]).toBe(photos[72].path);
  const active = host.querySelector<HTMLElement>('[data-grid-key="a71"] .thumbnail')!;
  expect(active.dataset).toMatchObject({ priority: "visible", rank: "0" });
  expect(host.querySelectorAll('[data-priority="visible"][data-rank="0"]')).toHaveLength(1);
  expect(host.querySelectorAll('[data-priority="loupe"]')).toHaveLength(0);
  expect(enabled(40)).toBe("false");
  expect(enabled(64)).toBe("true");
  expect(enabled(80)).toBe("true");
  expect(enabled(92)).toBe("false");
  const reversed = await move(194 * 15, 20);
  expect(reversed).toContain(photos[40].path);
  expect(reversed).toContain(photos[80].path);
  expect(reversed).not.toContain(photos[92].path);
  expect(reversed?.slice(0, 8)).toEqual([
    ...photos.slice(56, 60), ...photos.slice(52, 56),
  ].map(item => item.path));
  expect(active.dataset.priority).toBe("nearby");
  expect(vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2]
    .find(intent => intent.path === photos[71].path)?.priority).toBe("nearby");
  expect(enabled(40)).toBe("true");
  expect(enabled(80)).toBe("true");
  virtual.direction = null;
  await render("grid", photos);
  expect(enabled(92)).toBe("true");
  await act(async () => vi.advanceTimersByTimeAsync(60));
  expect(vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2].map(item => item.path))
    .toContain(photos[92].path);
});

it("does not rescan distant photos or a large selection when scrolling out and back", async () => {
  vi.useFakeTimers(); // Keep the independent background preloader outside the measured scroll.
  let distantReads = 0;
  const photos = Array.from({ length: 10_000 }, (_, index) => ({
    ...asset(index),
    get id() {
      if (index >= 1000) distantReads++;
      return `a${index}`;
    },
  }));
  const selectedIds = photos.map(photo => photo.id).reverse();
  const readLastPhoto = vi.fn(() => "a9999");
  Object.defineProperty(selectedIds, 0, { get: readLastPhoto });
  virtual.maxRows = 2;
  useWorkspaceStore.setState({ activeId: "a9999", selectedIds, burstGroupingEnabled: false });
  await render("grid", photos);
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(2499, { align: "center" });
  distantReads = 0;
  readLastPhoto.mockClear();
  virtual.firstRow = 100;
  await render("grid", photos);
  expect(host.querySelector('button.is-selected[title="/demo/a400.jpg"]')).not.toBeNull();
  virtual.firstRow = 0;
  await render("grid", photos);
  expect(host.querySelector('button.is-selected[title="/demo/a0.jpg"]')).not.toBeNull();
  expect(distantReads).toBe(0);
  expect(readLastPhoto).not.toHaveBeenCalled();
});

it("shows the pagination status outside the scrollable grid while loading", async () => {
  const firstPage = assets.slice(0, 1);
  await render("grid", firstPage, undefined, true);
  const scroller = host.querySelector(".asset-scroll");
  const status = host.querySelector(".loading-more[role='status']");
  expect(status?.textContent).toBe("Loading...");
  expect(status?.parentElement).toBe(scroller?.parentElement);

  await render("grid", firstPage);
  expect(host.querySelector(".loading-more")).toBeNull();
});

it("distinguishes same-name results in the existing metadata line only for cross-folder searches", async () => {
  const photos = ["/photos", "/photos/旅行/海边", "/photos/Trips/Coast"].map((folder, i) => ({
    ...asset(i), name: "same.jpg", path: `${folder}/same.jpg`, hasSidecar: true, rating: 3,
  }));
  await render("grid", photos, undefined, false, "/photos");
  const cards = [...host.querySelectorAll<HTMLButtonElement>(".asset-card")];
  expect(cards.map(card => card.querySelector(".asset-card__name")?.textContent)).toEqual(photos.map(item => item.name));
  expect(cards.map(card => card.querySelector(".asset-card__meta .asset-card__source")?.textContent))
    .toEqual(["photos", "旅行/海边", "Trips/Coast"]);
  expect(cards.map(card => card.title)).toEqual(photos.map(item => item.path));
  expect(cards[0].querySelector(".asset-rating-badge")?.textContent).toBe("3");
  expect(cards[0].querySelector('[title="XMP sidecar"]')).not.toBeNull();
  expect(virtual.options.estimateSize(0)).toBe(194);
  await switchOrientation("portrait");
  expect(virtual.options.estimateSize(0)).toBe(274);
  await act(async () => useWorkspaceStore.setState({ gridMetadataVisible: false }));
  expect(cards[0].querySelector(".asset-rating-badge")).toBeNull();
  expect(cards[0].querySelector(".asset-card__source")?.textContent).toBe("photos");
  await render("grid", photos);
  expect(host.querySelector(".asset-card__source")).toBeNull();
  expect(host.querySelector(".asset-card__meta")?.textContent).toContain("jpg");
});

it("matches Windows folders by path component and leaves sibling prefixes intact", async () => {
  const photos = ["c:\\Photos\\旅行\\海边", "C:\\Photos-Old\\Coast"].map((folder, i) => ({
    ...asset(i), path: `${folder}\\a${i}.jpg`,
  }));
  await render("grid", photos, undefined, false, "C:\\Photos\\");
  expect([...host.querySelectorAll(".asset-card__source")].map(source => source.textContent))
    .toEqual(["旅行\\海边", "C:\\Photos-Old\\Coast"]);
});

it("drags the selected original files in grid order without collapsing selection", async () => {
  useWorkspaceStore.setState({ activeId: "a2", selectedIds: ["a2", "a0"] });
  await render("grid");
  const target = dragTarget('button[title="/demo/a2.jpg"]');
  await pointer(target, "pointerdown", 10);
  // Use the captured gesture when per-move button flags are absent.
  await pointer(target, "pointermove", 20, { buttons: 0 });
  await pointer(target, "pointermove", 40);
  await act(async () => target.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(api.startAssetDrag).toHaveBeenCalledExactlyOnceWith(["/demo/a0.jpg", "/demo/a2.jpg"], "/demo/a2.jpg");
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["a2", "a0"]);
  expect(target.hasPointerCapture(1)).toBe(false);
  await act(async () => target.click()); // Keyboard activation has detail 0.
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["a2"]);
});

it("drags only an unselected photo and keeps the following click usable", async () => {
  useWorkspaceStore.setState({ activeId: "a0", selectedIds: ["a0", "a1"] });
  await render("grid");
  const target = dragTarget('button[title="/demo/a2.jpg"]');
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 20);
  expect(api.startAssetDrag).toHaveBeenCalledExactlyOnceWith(["/demo/a2.jpg"], "/demo/a2.jpg");
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["a2"]);
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointerup", 10);
  await act(async () => target.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true })));
  expect(useWorkspaceStore.getState().selectedIds).toEqual([]);
});

it("accepts the next photo click before drag completion and allows another drag immediately after", async () => {
  let complete!: () => void;
  api.startAssetDrag.mockImplementationOnce(() => new Promise<void>((resolve) => { complete = resolve; }));
  await render("grid");
  const source = dragTarget('button[title="/demo/a0.jpg"]');
  await pointer(source, "pointerdown", 10);
  await pointer(source, "pointermove", 20);
  await pointer(source, "pointerup", 20);

  const other = dragTarget('button[title="/demo/a1.jpg"]');
  await pointer(other, "pointerdown", 10);
  await pointer(other, "pointerup", 10);
  await act(async () => other.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["a1"]);
  // A late click from the completed gesture must not undo the new selection.
  await act(async () => source.dispatchEvent(new MouseEvent("click", { bubbles: true, detail: 1 })));
  expect(useWorkspaceStore.getState().activeId).toBe("a1");

  await act(async () => complete());
  await pointer(source, "pointerdown", 10);
  await pointer(source, "pointermove", 20);
  expect(api.startAssetDrag).toHaveBeenCalledTimes(2);
  expect(api.startAssetDrag).toHaveBeenLastCalledWith(["/demo/a0.jpg"], "/demo/a0.jpg");
});

it("ignores small motion, cancelled gestures, right clicks, and browser demo drags", async () => {
  await render("grid");
  const target = dragTarget('button[title="/demo/a0.jpg"]');
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 12);
  await pointer(target, "pointercancel", 12);
  await pointer(target, "pointermove", 30);
  await pointer(target, "pointerdown", 10, { button: 2 });
  await pointer(target, "pointermove", 30);
  api.isTauri.mockReturnValue(false);
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 30);
  expect(api.startAssetDrag).not.toHaveBeenCalled();
});

it("drags a loupe filmstrip original without Alt even when multiple grid photos were selected", async () => {
  useWorkspaceStore.setState({ activeId: "a2", selectedIds: ["a0", "a2"] });
  await render("loupe");
  const target = dragTarget('[data-filmstrip-asset-id="a2"]');
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 20);
  expect(api.startAssetDrag).toHaveBeenCalledExactlyOnceWith(["/demo/a2.jpg"], "/demo/a2.jpg");
});

it("does not export from the fitted loupe image with or without Alt", async () => {
  useWorkspaceStore.setState({ activeId: "a2", selectedIds: ["a2"] });
  await render("loupe");
  const target = dragTarget(".loupe__render");
  for (const altKey of [false, true]) {
    await pointer(target, "pointerdown", 10, { altKey });
    await pointer(target, "pointermove", 20, { altKey });
    await pointer(target, "pointerup", 20, { altKey });
  }
  expect(api.startAssetDrag).not.toHaveBeenCalled();
});

it("keeps zoomed loupe panning with or without Alt and exports only from the filmstrip", async () => {
  vi.stubGlobal("ResizeObserver", class extends ResizeObserverStub {
    constructor(private callback: (entries: { contentRect: DOMRect }[]) => void) { super(); }
    observe(target?: Element) {
      if (target?.classList.contains("loupe__stage")) {
        target.getBoundingClientRect = () => new DOMRect(0, 0, 900, 600);
      }
      this.callback([{ contentRect: new DOMRect(0, 0, 900, 599) }]);
    }
  });
  client.setQueryData(assetDetailsQueryKey(assets[2]), { asset: assets[2], width: 6240, height: 4160 });
  useWorkspaceStore.setState({ activeId: "a2", selectedIds: ["a2"], loupeWheelZoom: false });
  await render("loupe");
  const target = dragTarget(".loupe__render");
  const stage = dragTarget(".loupe__stage");
  const image = host.querySelector<HTMLElement>(".loupe__image")!;
  const scroll = () => stage.dispatchEvent(new WheelEvent("wheel", {
    bubbles: true, cancelable: true, deltaX: 20, deltaY: 30,
  }));
  await act(async () => { scroll(); });
  expect(stage.classList.contains("is-zoomed")).toBe(false);
  expect(image.style.transform).toBe("translate3d(0px, 0px, 0px)");
  await act(async () => host.querySelector<HTMLButtonElement>('button[title="zoomIn"]')!.click());
  expect(stage.classList.contains("is-zoomed")).toBe(true);
  await pointer(target, "pointerdown", 10, { buttons: 0 });
  expect(stage.classList.contains("is-dragging")).toBe(true);
  const nativeDrag = new Event("dragstart", { bubbles: true, cancelable: true });
  await act(async () => target.dispatchEvent(nativeDrag));
  expect(nativeDrag.defaultPrevented).toBe(true);
  await pointer(stage, "pointermove", 20, { buttons: 0 });
  expect(image.style.transform).toBe("translate3d(10px, 0px, 0px)");
  await pointer(stage, "lostpointercapture", 20, { buttons: 0 });
  await pointer(stage, "pointermove", 30, { buttons: 0 });
  expect(image.style.transform).toBe("translate3d(10px, 0px, 0px)");
  expect(stage.classList.contains("is-dragging")).toBe(false);
  expect(api.startAssetDrag).not.toHaveBeenCalled();
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointercancel", 20);
  expect(stage.classList.contains("is-dragging")).toBe(false);
  await pointer(target, "pointerdown", 10, { altKey: true });
  await pointer(target, "pointermove", 20, { altKey: true });
  expect(api.startAssetDrag).not.toHaveBeenCalled();
  expect(stage.classList.contains("is-dragging")).toBe(true);
  await pointer(target, "pointerup", 20, { altKey: true });
  await act(async () => { scroll(); scroll(); });
  expect(image.style.transform).toBe("translate3d(-20px, -60px, 0px)");
  const filmstrip = dragTarget('[data-filmstrip-asset-id="a2"]');
  await pointer(filmstrip, "pointerdown", 10);
  await pointer(filmstrip, "pointermove", 20);
  expect(api.startAssetDrag).toHaveBeenCalledExactlyOnceWith(["/demo/a2.jpg"], "/demo/a2.jpg");
  expect(stage.classList.contains("is-dragging")).toBe(false);
  // Fitted width is 898.5 px. Rounding it before zoom changes the edge.
  await act(async () => {
    stage.dispatchEvent(new WheelEvent("wheel", {
      bubbles: true, cancelable: true, deltaX: 2000, deltaY: 2000,
    }));
  });
  const [x, y] = image.style.transform.slice("translate3d(".length).split(",").map(parseFloat);
  expect(x).toBeCloseTo(-111.5625);
  expect(y).toBeCloseTo(-74.375);
});

it("shows native drag failures and permits another attempt", async () => {
  api.startAssetDrag.mockRejectedValueOnce(new Error("File disappeared"));
  await render("grid");
  const target = dragTarget('button[title="/demo/a0.jpg"]');
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 20);
  expect(host.querySelector('[role="alert"]')?.textContent).toContain("File disappeared");
  await pointer(target, "pointerdown", 10);
  await pointer(target, "pointermove", 20);
  expect(api.startAssetDrag).toHaveBeenCalledTimes(2);
  expect(host.querySelector('[role="alert"]')).toBeNull();
});

afterEach(async () => {
  await act(async () => root.unmount());
  clearFolderThumbnails();
  host.remove();
  client.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("centers the restored photo once and leaves selection alone", async () => {
  useWorkspaceStore.setState({ activeId: "a0", selectedIds: ["a0"] });
  await render("grid");
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(0, { align: "center" });
  virtual.scrollToIndex.mockClear();
  await select("a20");
  expect(virtual.scrollToIndex).not.toHaveBeenCalled();
});

it("keeps the selected photo in view when the grid orientation changes", async () => {
  // a8 restores to landscape row 2 and would move to portrait row 1, so a
  // re-run of the restore would hijack the viewport from the new selection.
  useWorkspaceStore.setState({ activeId: "a8", selectedIds: ["a8"] });
  await render("grid");
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(2, { align: "center" });
  await select("a20");
  virtual.scrollToIndex.mockClear();
  virtual.measure.mockClear();

  await switchOrientation("portrait");

  // a20 moves from landscape row 5 (4 columns) to portrait row 3 (6 columns),
  // and the restored photo no longer re-centers the viewport.
  expect(virtual.measure).toHaveBeenCalled();
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(3, { align: "auto" });
  expect(virtual.scrollToIndex).not.toHaveBeenCalledWith(expect.anything(), { align: "center" });
});

it("supports shift and control multi-selection while styling only the focus as active", async () => {
  await render("grid");
  const first = host.querySelector<HTMLButtonElement>('button[title="/demo/a1.jpg"]')!;
  const fourth = host.querySelector<HTMLButtonElement>('button[title="/demo/a4.jpg"]')!;
  const sixth = host.querySelector<HTMLButtonElement>('button[title="/demo/a6.jpg"]')!;

  await act(async () => first.click());
  await act(async () => fourth.dispatchEvent(new MouseEvent("click", { bubbles: true, shiftKey: true })));
  expect(useWorkspaceStore.getState()).toMatchObject({
    selectedIds: ["a1", "a2", "a3", "a4"],
    activeId: "a4",
  });
  expect(first.classList.contains("is-selected")).toBe(true);
  expect(first.classList.contains("is-active")).toBe(false);
  expect(fourth.classList.contains("is-active")).toBe(true);

  await act(async () => sixth.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true })));
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["a1", "a2", "a3", "a4", "a6"]);
  expect(sixth.classList.contains("is-active")).toBe(true);
  expect(fourth.classList.contains("is-active")).toBe(false);
});

it("deletes the current multi-selection from the context menu", async () => {
  await render("grid");
  const first = host.querySelector<HTMLButtonElement>('button[title="/demo/a1.jpg"]')!;
  const second = host.querySelector<HTMLButtonElement>('button[title="/demo/a2.jpg"]')!;
  await act(async () => first.click());
  await act(async () => second.dispatchEvent(new MouseEvent("click", { bubbles: true, ctrlKey: true })));
  await act(async () => first.querySelector(".thumbnail")?.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true })));

  const deleteButton = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
    .find((button) => button.textContent === "deleteSelected".replace("{count}", "2"));
  expect(deleteButton?.textContent).toBe("deleteSelected");
  await act(async () => deleteButton?.click());
  expect(document.querySelector('[role="alertdialog"]')).toBeNull();
  expect(trashAssets).toHaveBeenCalledWith([assets[1], assets[2]]);
});

it("expands a collapsed burst from its cover and updates the virtual row count", async () => {
  api.scanBurstGroups.mockResolvedValue([{
    representative: "/demo/a0.jpg",
    members: Array.from({ length: 6 }, (_, index) => `/demo/a${index}.jpg`),
  }]);
  await render("grid");
  await act(async () => undefined);

  // Six frames collapse to one tile: 24 - 5 = 19 visible items, or five rows.
  expect(virtual.options.count).toBe(5);
  expect(host.querySelector('button[title="/demo/a1.jpg"]')).toBeNull();

  const cover = host.querySelector<HTMLButtonElement>('button[title="/demo/a0.jpg"]');
  expect(cover).not.toBeNull();
  const expandClick = new MouseEvent("click", { bubbles: true });
  Object.defineProperty(expandClick, "timeStamp", { value: 100 });
  await act(async () => cover?.dispatchEvent(expandClick));

  const initialDoubleClick = new MouseEvent("dblclick", { bubbles: true });
  Object.defineProperty(initialDoubleClick, "timeStamp", { value: 200 });
  await act(async () => cover?.dispatchEvent(initialDoubleClick));
  expect(useWorkspaceStore.getState().view).toBe("grid");

  expect(virtual.options.count).toBe(6);
  const secondFrame = host.querySelector<HTMLButtonElement>('button[title="/demo/a1.jpg"]');
  expect(secondFrame).not.toBeNull();
  expect(host.querySelectorAll(".asset-card.is-burst-expanded")).toHaveLength(6);
  await act(async () => secondFrame?.click());
  expect(useWorkspaceStore.getState().activeId).toBe("a1");

  virtual.scrollToIndex.mockClear();
  const collapse = secondFrame?.querySelector<HTMLElement>(".asset-card__burst");
  expect(collapse).not.toBeNull();
  await act(async () => collapse?.click());
  expect(virtual.options.count).toBe(5);
  expect(useWorkspaceStore.getState().activeId).toBe("a0");
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(0, { align: "start" });
});

it("keeps the collapsed representative in place when it remains visible", async () => {
  api.scanBurstGroups.mockResolvedValue([{
    representative: "/demo/a0.jpg",
    members: Array.from({ length: 6 }, (_, index) => `/demo/a${index}.jpg`),
  }]);
  await render("grid");
  await act(async () => undefined);
  const scroll = host.querySelector<HTMLElement>(".asset-scroll");
  Object.defineProperty(scroll, "clientHeight", { value: 500 });

  const cover = host.querySelector<HTMLButtonElement>('button[title="/demo/a0.jpg"]');
  await act(async () => cover?.click());
  virtual.scrollToIndex.mockClear();
  const secondFrame = host.querySelector<HTMLButtonElement>('button[title="/demo/a1.jpg"]');
  const collapse = secondFrame?.querySelector<HTMLElement>(".asset-card__burst");
  await act(async () => collapse?.click());

  expect(virtual.scrollToIndex).not.toHaveBeenCalled();
});

it("opens loupe only when a burst was already expanded before the double click", async () => {
  api.scanBurstGroups.mockResolvedValue([{
    representative: "/demo/a0.jpg",
    members: ["/demo/a0.jpg", "/demo/a1.jpg"],
  }]);
  await render("grid");
  await act(async () => undefined);
  const cover = host.querySelector<HTMLButtonElement>('button[title="/demo/a0.jpg"]');

  const expandClick = new MouseEvent("click", { bubbles: true });
  Object.defineProperty(expandClick, "timeStamp", { value: 100 });
  await act(async () => cover?.dispatchEvent(expandClick));
  const expandedDoubleClick = new MouseEvent("dblclick", { bubbles: true });
  Object.defineProperty(expandedDoubleClick, "timeStamp", { value: 1_000 });
  await act(async () => cover?.dispatchEvent(expandedDoubleClick));

  expect(useWorkspaceStore.getState().view).toBe("loupe");
});

it("publishes the first burst groups before the remaining paths finish scanning", async () => {
  const manyAssets = Array.from({ length: 100 }, (_, index) => asset(index));
  let finishSecondBatch: ((groups: []) => void) | undefined;
  api.scanBurstGroups
    .mockResolvedValueOnce([{
      representative: "/demo/a0.jpg",
      members: ["/demo/a0.jpg", "/demo/a1.jpg"],
    }])
    .mockImplementationOnce(() => new Promise((resolve) => {
      finishSecondBatch = resolve;
    }));

  await render("grid", manyAssets);
  await act(async () => undefined);

  expect(api.scanBurstGroups.mock.calls[0]?.[0]).toHaveLength(24);
  expect(api.scanBurstGroups.mock.calls[1]?.[0]).toHaveLength(88);
  expect(host.querySelector('button[title="/demo/a1.jpg"]')).toBeNull();

  await act(async () => finishSecondBatch?.([]));
});

it("retains the reviewed loupe photo through empty and changed filtered pages", async () => {
  useWorkspaceStore.setState({activeId:"a20",selectedIds:["a20"]});
  await render("loupe",assets,assets[20]);
  await render("loupe",[],assets[20]);
  expect(host.querySelector(".loupe__render")?.getAttribute("data-asset-id")).toBe("a20");
  expect(host.querySelector(".loupe__caption")?.textContent).toContain("不在当前筛选列表中");
  expect(useWorkspaceStore.getState().activeId).toBe("a20");
  await render("loupe",[assets[0]],assets[20]);
  expect(host.querySelector(".loupe__render")?.getAttribute("data-asset-id")).toBe("a20");
  expect(useWorkspaceStore.getState().activeId).toBe("a20");
  await render("loupe",[assets[0],assets[20]],assets[20]);
  expect(host.querySelector(".loupe__caption")?.textContent).not.toContain("不在当前筛选列表中");
  await select("a0");
  expect(host.querySelector(".loupe__render")?.getAttribute("data-asset-id")).toBe("a0");
});

const mouseBinding = (key: string) => ({ key, ctrl: false, alt: false, shift: false, meta: false });

it("navigates the grid once per side-button click and suppresses settings/input/menu actions", async () => {
  useWorkspaceStore.getState().setShortcut("grid.moveRight", 1, mouseBinding("mbtn_forward"));
  await render("grid");
  await select("a0");
  const down = new MouseEvent("mousedown", { button: 4, bubbles: true, cancelable: true });
  await act(async () => host.dispatchEvent(down));
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
  expect(down.defaultPrevented).toBe(true);
  for (const type of ["mouseup", "auxclick"]) {
    const release = new MouseEvent(type, { button: 4, bubbles: true, cancelable: true });
    await act(async () => host.dispatchEvent(release));
    expect(release.defaultPrevented).toBe(true);
  }
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
  await act(async () => useWorkspaceStore.setState({ settingsOpen: true }));
  await act(async () => host.dispatchEvent(new MouseEvent("mousedown", { button: 4, bubbles: true, cancelable: true })));
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
  await act(async () => useWorkspaceStore.setState({ settingsOpen: false }));
  for (const html of ["<input>", '<div role="dialog"><svg></svg></div>', '<div role="menu"><button></button></div>']) {
    const container = document.createElement("div");
    container.innerHTML = html;
    host.append(container);
    await act(async () => container.querySelector("input, svg, button")!.dispatchEvent(
      new MouseEvent("mousedown", { button: 4, bubbles: true, cancelable: true }),
    ));
    expect(useWorkspaceStore.getState().activeId).toBe("a1");
    container.remove();
  }
});

it("uses bound loupe wheels and middle buttons without invoking target zoom handlers", async () => {
  useWorkspaceStore.getState().setShortcut("loupe.nextAsset", 1, mouseBinding("wheel_down"));
  useWorkspaceStore.getState().setShortcut("loupe.toggleFocusAreas", 1, mouseBinding("mbtn_mid"));
  await render("loupe");
  const stage = host.querySelector<HTMLElement>(".loupe__stage")!;
  const targetWheel = vi.fn();
  stage.addEventListener("wheel", targetWheel);
  const wheel = new WheelEvent("wheel", { deltaY: 100, bubbles: true, cancelable: true });
  await act(async () => stage.dispatchEvent(wheel));
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
  expect(wheel.defaultPrevented).toBe(true);
  expect(targetWheel).not.toHaveBeenCalled();
  const visible = useWorkspaceStore.getState().focusAreasVisible;
  await act(async () => stage.dispatchEvent(new MouseEvent("mousedown", { button: 1, bubbles: true, cancelable: true })));
  expect(useWorkspaceStore.getState().focusAreasVisible).toBe(!visible);
  const unbound = new WheelEvent("wheel", { deltaX: 100, bubbles: true, cancelable: true });
  await act(async () => stage.dispatchEvent(unbound));
  expect(targetWheel).toHaveBeenCalledOnce();
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
});

it("applies file overrides once, falls back across scopes, and freezes the original selection before moving", async () => {
  useWorkspaceStore.setState({
    leftPanelOpen: true, inspectorOpen: true,
    inputConfig: { path: "input.toml", issues: [], bindings: [
      { input: mouseBinding("arrowright"), scope: "both", commands: ["ui.settings"], repeat: false },
      { input: mouseBinding("arrowright"), scope: "grid", commands: [], repeat: false },
      { input: mouseBinding("arrowright"), scope: "loupe", commands: [
        "ui.toggleSidebar", "ui.toggleInspector", "marking.rating5", "marking.colorGreen", "marking.accept", "loupe.nextAsset",
      ], repeat: false },
    ] },
  });
  const press = async (repeat = false) => {
    const event = new KeyboardEvent("keydown", { key: "ArrowRight", cancelable: true, repeat });
    await act(async () => window.dispatchEvent(event));
    expect(event.defaultPrevented).toBe(true);
  };
  await render("grid");
  await select("a0");
  await press();
  expect(useWorkspaceStore.getState()).toMatchObject({ activeId: "a0", settingsOpen: false });
  await render("loupe");
  await press();
  await press(true);
  expect(useWorkspaceStore.getState()).toMatchObject({
    activeId: "a1", leftPanelOpen: false, inspectorOpen: false, settingsOpen: false,
  });
  expect(api.patchMetadata).toHaveBeenCalledExactlyOnceWith(["/demo/a0.jpg"], {
    rating: 5, colorLabel: "Green", pickLabel: "accepted",
  });
  await act(async () => useWorkspaceStore.getState().resetShortcuts());
  await press(true);
  expect(useWorkspaceStore.getState().activeId).toBe("a1");
});

it("does not leak file commands through menus, editors, composition, or the shortcut recorder", async () => {
  useWorkspaceStore.setState({
    inspectorOpen: true,
    inputConfig: { path: "input.toml", issues: [], bindings: [
      { input: mouseBinding("wheel_down"), scope: "both", commands: ["ui.toggleInspector"], repeat: false },
      { input: mouseBinding("v"), scope: "grid", commands: ["ui.toggleInspector"], repeat: false },
    ] },
  });
  await render("grid");
  const wheel = async () => {
    const event = new WheelEvent("wheel", { deltaY: 1, bubbles: true, cancelable: true });
    await act(async () => host.dispatchEvent(event));
    return event.defaultPrevented;
  };
  const menu = document.createElement("div");
  menu.setAttribute("role", "menu");
  host.append(menu);
  expect(await wheel()).toBe(false);
  menu.remove();
  const editor = document.createElement("input");
  host.append(editor);
  await act(async () => editor.dispatchEvent(new KeyboardEvent("keydown", { key: "v", bubbles: true })));
  await act(async () => window.dispatchEvent(new KeyboardEvent("keydown", { key: "v", isComposing: true })));
  await act(async () => useWorkspaceStore.setState({ settingsOpen: true }));
  expect(await wheel()).toBe(false);
  expect(useWorkspaceStore.getState().inspectorOpen).toBe(true);
  await act(async () => useWorkspaceStore.setState({ settingsOpen: false }));
  expect(await wheel()).toBe(true);
  expect(useWorkspaceStore.getState().inspectorOpen).toBe(false);
});
