// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { addLibraryRoot, getPersonTupleAsset, listAssets, listLibraryRoots, removeLibraryRoot, startTagScan } from "@/lib/api";
import { saveFolderOnboarding } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/api")>(),
  listAssets: vi.fn(),
  preloadAssetThumbnail: vi.fn(async () => undefined),
}));
vi.mock("@/components/browsing/Thumbnail", () => ({ Thumbnail: () => null }));
vi.mock("@tanstack/react-virtual", () => ({
  useVirtualizer: ({ count, estimateSize }: { count: number; estimateSize: (index: number) => number }) => ({
    getVirtualItems: () => Array.from({ length: count }, (_, index) => {
      const size = estimateSize(index);
      return { index, key: index, start: index * size, end: (index + 1) * size, size, lane: 0 };
    }),
    getTotalSize: () => count * estimateSize(0),
    measure: () => {},
    scrollToIndex: () => {},
  }),
}));

it("locates a tagged folder and selects a tagged photo loaded on a later Browse page", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  const library = "/demo/Field Notes";
  const directory = `${library}/Trips/Coast`;
  const photo = await getPersonTupleAsset(`${directory}/proof-select.jpg`);
  const first = await getPersonTupleAsset(`${directory}/contact-sheet.webp`);
  vi.mocked(listAssets).mockImplementation(async (_session, path, _query, cursor) => {
    if (path !== directory) return { items: [], total: 0 };
    if (!cursor) return { items: [first], total: 2, nextCursor: 1 };
    return { items: [photo], total: 2 };
  });
  await addLibraryRoot(library);
  await startTagScan(library);
  await vi.advanceTimersByTimeAsync(2000);
  saveFolderOnboarding("done");
  const initialState = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ sidebarMode: "tags", locale: "en", view: "grid", activeId: undefined, selectedIds: [] });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const advance = () => act(async () => { await vi.advanceTimersByTimeAsync(100); });
  const folder = () => host.querySelector<HTMLButtonElement>(`.tag-folder-card[title="${directory}"]`)!;
  const locate = async (card: HTMLButtonElement) => {
    await act(async () => card.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })));
    const menuItem = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find((button) => button.textContent === "Locate in Browse");
    expect(menuItem).toBeDefined();
    await act(async () => menuItem!.click());
    await advance();
  };

  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await advance();
    await locate(folder());
    expect(useWorkspaceStore.getState().sidebarMode).toBe("browse");
    await advance();
    expect(host.querySelector(".folder-root .tree-row--active")?.textContent).toContain("Coast");
    expect(useWorkspaceStore.getState().activeId).toBeUndefined();

    await act(async () => useWorkspaceStore.getState().setSidebarMode("tags"));
    await advance();
    await act(async () => folder().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    await advance();
    await act(async () => useWorkspaceStore.setState({ search: "other", minimumRating: 5, colorLabels: ["Red"] }));
    await locate(host.querySelector<HTMLButtonElement>(`.asset-card[title="${photo.path}"]`)!);
    await advance();
    expect(useWorkspaceStore.getState()).toMatchObject({
      sidebarMode: "browse", view: "grid", activeId: photo.id, selectedIds: [photo.id], search: "", colorLabels: [],
    });
    expect(useWorkspaceStore.getState().minimumRating).toBeUndefined();
    expect(host.querySelector(".asset-card.is-selected")?.getAttribute("title")).toBe(photo.path);
    expect(document.activeElement?.getAttribute("title")).toBe(photo.path);
    expect(vi.mocked(listAssets).mock.calls.some(([, path, , cursor]) => path === directory && cursor === 1)).toBe(true);
    expect(await listLibraryRoots()).toEqual([library]);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    await removeLibraryRoot(library);
    useWorkspaceStore.setState(initialState);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
