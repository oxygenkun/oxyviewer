// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { reconcilePreviewSchedule, requestMetadata } from "@/lib/api";
import { Filmstrip } from "./Filmstrip";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";

interface VirtualOptions {
  count: number;
  estimateSize: (index: number) => number;
  gap?: number;
  observeElementOffset: (
    instance: { scrollOffset: number; scrollRect: { width: number } }, notify: () => void,
  ) => (offset: number, scrolling: boolean) => void;
}

const virtual = vi.hoisted(() => ({
  options: undefined as unknown as VirtualOptions,
  first: 0,
  size: 40,
  direction: null as "forward" | "backward" | null,
  measure: vi.fn(),
  scrollToIndex: vi.fn(),
}));

vi.mock("@tanstack/react-virtual", () => {
  // Mirror the real hook: the instance is stable while its options change per render.
  const instance = {
    get isScrolling() { return virtual.direction !== null; },
    get scrollDirection() { return virtual.direction; },
    getVirtualItems: () => {
      const { count, estimateSize, gap = 0 } = virtual.options;
      const size = estimateSize(0) + gap;
      return Array.from({ length: Math.min(virtual.size, count - virtual.first) }, (_, offset) => {
        const index = virtual.first + offset;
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
    reconcilePreviewSchedule: vi.fn(() => Promise.resolve(true)),
    requestMetadata: vi.fn(() => Promise.resolve([])),
    getBatchedAssetTags: vi.fn(() => Promise.resolve([])),
  };
});

vi.mock("./Thumbnail", () => ({
  Thumbnail: ({ enabled, rank }: { enabled: boolean; rank: number }) => (
    <span className="thumbnail" data-enabled={enabled} data-rank={rank} />
  ),
}));
vi.mock("@/components/loupe/FilmstripPreviewPreloader", () => ({ FilmstripPreviewPreloader: () => null }));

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

const assets = Array.from({ length: 40 }, (_, index) => asset(index));

let root: Root;
let host: HTMLDivElement;
let client: QueryClient;

const render = async (active: AssetSummary, photos = assets, viewport?: ViewportAssets) => {
  await act(async () => root.render(
    <QueryClientProvider client={client}>
      <Filmstrip
        active={active}
        assets={photos}
        viewport={viewport}
        nearbyPreviewAssets={[]}
        total={photos.length}
        fetchNextPage={vi.fn()}
        hasNextPage={false}
        isFetchingNextPage={false}
        onAssetContextMenu={vi.fn()}
        onAssetDrag={vi.fn()}
      />
    </QueryClientProvider>,
  ));
};

const switchOrientation = async (orientation: "landscape" | "portrait") => {
  await act(async () => useWorkspaceStore.getState().setThumbnailOrientation(orientation));
};

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  virtual.first = 0;
  virtual.size = 40;
  virtual.direction = null;
  virtual.measure.mockClear();
  virtual.scrollToIndex.mockClear();
  useWorkspaceStore.setState({
    view: "loupe",
    thumbnailOrientation: "landscape",
    activeId: "a20",
    selectedIds: ["a20"],
    settingsOpen: false,
  });
  client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  host = document.createElement("div");
  document.body.appendChild(host);
  root = createRoot(host);
});

afterEach(async () => {
  await act(async () => root.unmount());
  host.remove();
  client.clear();
  vi.useRealTimers();
  vi.unstubAllGlobals();
});

it("keeps the active filmstrip item framed when the orientation changes", async () => {
  await render(assets[20]);
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(20, { align: "auto" });
  virtual.scrollToIndex.mockClear();
  virtual.measure.mockClear();

  await switchOrientation("portrait");

  // Portrait items are narrower, so the same offset can push the active item out.
  expect(virtual.measure).toHaveBeenCalled();
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(20, { align: "auto" });
});

it("frames the active item when the selection moves", async () => {
  await render(assets[20]);
  virtual.scrollToIndex.mockClear();

  await act(async () => useWorkspaceStore.getState().select("a30"));
  await render(assets[30]);

  expect(virtual.scrollToIndex).toHaveBeenCalledWith(30, { align: "auto" });
});

it("reuses the active position and selection through a 100,000-item jump and reversal", async () => {
  const photos = Array.from({ length: 100_000 }, (_, i) => asset(i));
  const active = photos[99_999];
  const selectedIds = photos.map(photo => photo.id).reverse();
  const readSelection = vi.fn(() => active.id);
  Object.defineProperty(selectedIds, 0, { get: readSelection });
  const viewport: ViewportAssets = {
    loaded: photos, remotePages: [],
    at: index => photos[index],
    indexOf: vi.fn((id?: string) => photos.findIndex(photo => photo.id === id)),
    request: vi.fn(), step: vi.fn(), range: vi.fn(), retry: vi.fn(), busy: false,
  };
  useWorkspaceStore.setState({ activeId: active.id, selectedIds });
  await render(active, photos, viewport);
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(99_999, { align: "auto" });
  virtual.scrollToIndex.mockClear();
  readSelection.mockClear();
  for (const first of [50_000, 0]) {
    virtual.first = first;
    await render(active, photos, { ...viewport, busy: first > 0 });
    expect(host.querySelector(`[data-filmstrip-asset-id="a${first}"].is-selected`)).not.toBeNull();
  }
  expect(virtual.scrollToIndex).not.toHaveBeenCalled();
  expect(viewport.indexOf).toHaveBeenCalledTimes(1);
  expect(readSelection).not.toHaveBeenCalled();

  await act(async () => useWorkspaceStore.setState({ activeId: "a2", selectedIds: ["a1", "a2"] }));
  await render(photos[2], photos, viewport);
  expect(virtual.scrollToIndex).toHaveBeenCalledWith(2, { align: "auto" });
  expect(host.querySelectorAll(".is-selected")).toHaveLength(2);
  expect(host.querySelector('[data-filmstrip-asset-id="a2"].is-active.is-selected')).not.toBeNull();
});

it("defers only the far leading edge after a jump and leaves all twelve trailing cards for reversal", async () => {
  vi.useFakeTimers();
  virtual.size = 30; // 6 visible and 12 on either side
  const photos = Array.from({ length: 120 }, (_, i) => asset(i));
  const active = photos[69];
  await render(active, photos);
  const strip = host.querySelector<HTMLElement>(".filmstrip")!;
  const pitch = virtual.options.estimateSize(0) + virtual.options.gap!;
  const width = 6 * pitch;
  Object.defineProperty(strip, "clientWidth", { value: width });
  const move = async (first: number, scrolling = true) => {
    const offset = first * pitch;
    virtual.first = first - 12;
    virtual.direction = !scrolling ? null : offset > strip.scrollLeft ? "forward" : "backward";
    const instance = { scrollOffset: strip.scrollLeft, scrollRect: { width } };
    virtual.options.observeElementOffset(instance, () => {})(offset, scrolling);
    strip.scrollLeft = offset;
    await render(active, photos);
    await act(async () => vi.advanceTimersByTimeAsync(60));
    return vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)![2];
  };
  const card = (index: number) => host.querySelector<HTMLElement>(
    `[data-filmstrip-asset-id="a${index}"] .thumbnail`,
  )!.dataset;
  const forward = await move(52);
  expect(card(69).enabled).toBe("true"); // active, outside the jump margin
  for (let i = 40; i < 68; i++) expect(card(i).enabled).toBe("true");
  expect(card(68).enabled).toBe("false");
  expect(forward[0]).toMatchObject({ path: active.path, priority: "loupe" });
  expect(forward.some(item => item.path === photos[68].path)).toBe(false);
  expect(forward.find(item => item.priority === "nearby")?.path).toBe(photos[58].path);
  expect(Number(card(58).rank)).toBeLessThan(Number(card(51).rank));
  const reverse = await move(28);
  expect(reverse.find(item => item.priority === "nearby")?.path).toBe(photos[27].path);
  expect(Number(card(27).rank)).toBeLessThan(Number(card(34).rank));
  expect(card(16).enabled).toBe("false");
  expect(card(17).enabled).toBe("false");
  for (let i = 18; i < 46; i++) expect(card(i).enabled).toBe("true");
  const idle = await move(28, false);
  expect(idle.some(item => item.path === photos[16].path)).toBe(true);
  expect(card(16).enabled).toBe("true");
  await move(30);
  expect(card(47).enabled).toBe("true"); // the full margin on continuous motion
});

it("rechecks the active photo when only the file version or sidecar presence changes", async () => {
  const read = vi.mocked(requestMetadata);
  read.mockClear();
  const original = assets[20];
  await render(original);
  await render({ ...original, rating: 3 });
  await render({ ...original, sizeBytes: 2048 });
  await render({ ...original, sizeBytes: 2048, hasSidecar: true });
  await render({ ...original, kind: "video" });
  expect(read.mock.calls).toEqual(Array(3).fill([[original.path], "visible"]));
});
