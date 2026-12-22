// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { addLibraryRoot, checkLibraryRoot, getPersonTupleAsset, listAssets, listLibraryRoots, patchMetadata, removeLibraryRoot, startTagScan } from "@/lib/api";
import { saveFolderOnboarding } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/api")>(),
  listAssets: vi.fn(),
  checkLibraryRoot: vi.fn(async () => undefined),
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

it("filters tagged photos in the workspace and locates a match on a later Browse page", async () => {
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
  await patchMetadata([photo.path], { pickLabel: "accepted" });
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
    const workspace = host.querySelector(".workspace--tags")!;
    expect([...workspace.children].slice(0, 3).map((row) => row.className)).toEqual(["toolbar", "filterbar", "tag-pathbar"]);
    expect(workspace.querySelector('.tag-pathbar > nav + button.tag-folder-layout[aria-haspopup="menu"]')).not.toBeNull();
    expect(workspace.querySelector(".tag-scan")).toBeNull();
    const scanButton = host.querySelector('.tag-sidebar .tag-scan__scope > button[aria-label="Scan scope"][aria-haspopup="menu"] + button');
    expect(scanButton?.textContent?.trim()).toBe("Scan");
    const cards = () => [...host.querySelectorAll(".tag-folder-card")].map((card) => card.getAttribute("title"));
    const ascending = cards();
    expect(ascending.length).toBeGreaterThan(1);
    await act(async () => workspace.querySelector<HTMLButtonElement>('.filterbar__sort button[aria-label="Ascending"]')!.click());
    await advance();
    expect(cards()).toEqual([...ascending].reverse());
    await locate(folder());
    expect(useWorkspaceStore.getState().sidebarMode).toBe("browse");
    await advance();
    expect(host.querySelector(".folder-root .tree-row--active")?.textContent).toContain("Coast");
    expect(useWorkspaceStore.getState().activeId).toBeUndefined();

    await act(async () => useWorkspaceStore.getState().setSidebarMode("tags"));
    await advance();
    await act(async () => host.querySelector<HTMLButtonElement>('.tag-sidebar .tree-row__main[title="Places"]')!.click());
    await advance();
    const search = host.querySelector<HTMLInputElement>(".workspace--tags .search-field input")!;
    await act(async () => {
      Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(search, "proof #Coast");
      search.dispatchEvent(new Event("input", { bubbles: true }));
    });
    await advance();
    const suggestion = [...host.querySelectorAll<HTMLElement>('.search-field [role="option"]')]
      .find((option) => option.textContent === "Places › Coast");
    expect(suggestion).toBeDefined();
    await act(async () => suggestion!.click());
    await advance();
    expect(search.value).toBe("proof");
    expect(cards()).toEqual([directory]);
    await act(async () => folder().dispatchEvent(new MouseEvent("dblclick", { bubbles: true })));
    await advance();
    const toggle = async (label: string) => {
      const control = host.querySelector<HTMLButtonElement>(`.workspace--tags .filterbar button[aria-label="${label}"]`);
      expect(control).not.toBeNull();
      await act(async () => control!.click());
      await advance();
    };
    await toggle("4★+");
    await toggle("Green");
    await toggle("Rejected");
    expect(host.querySelector(".workspace-empty")?.textContent).toContain("No matching photos here");
    await toggle("Accepted");
    expect([...host.querySelectorAll(".asset-card")].map((card) => card.getAttribute("title"))).toEqual([photo.path]);
    expect(useWorkspaceStore.getState().minimumRating).toBeUndefined();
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
    await patchMetadata([photo.path], { pickLabel: null });
    await removeLibraryRoot(library);
    useWorkspaceStore.setState(initialState);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});

it("locates a scoped result in its original folder and ignores a late availability check", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} unobserve() {} disconnect() {} });
  vi.stubGlobal("CSS", { escape: (value: string) => value });
  const library = "/demo/Field Notes";
  const directory = library + "/Trips/Coast";
  const photo = await getPersonTupleAsset(directory + "/proof-select.jpg");
  await addLibraryRoot(library);
  saveFolderOnboarding("done");
  const original = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ sidebarMode: "browse", search: "proof", searchScope: "root",
    locale: "en", view: "grid", activeId: undefined, selectedIds: [] });
  vi.mocked(listAssets).mockImplementation(async (_id, path, query) =>
    query.search || path === directory ? { items: [photo], total: 1 } : { items: [], total: 0 });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.body.appendChild(document.createElement("div"));
  const root = createRoot(host);
  const advance = () => act(async () => { await vi.advanceTimersByTimeAsync(100); });
  const card = () => host.querySelector<HTMLButtonElement>('.asset-card')!;
  const locate = async () => {
    await act(async () => card().dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })));
    const command = [...document.querySelectorAll<HTMLButtonElement>('[role="menuitem"]')]
      .find(button => button.textContent === "Browse Containing Folder")!;
    await act(async () => command.click());
  };
  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await advance();
    await advance();
    expect(card().querySelector(".asset-card__source")?.textContent).toBe("Trips/Coast");
    let finish!: () => void;
    vi.mocked(checkLibraryRoot).mockImplementationOnce(() => new Promise<void>(resolve => { finish = resolve; }));
    await locate();
    await act(async () => useWorkspaceStore.getState().setSearch("select"));
    await advance();
    await act(async () => finish());
    expect(useWorkspaceStore.getState().search).toBe("select");
    await locate();
    await advance();
    await advance();
    expect(useWorkspaceStore.getState()).toMatchObject({ search: "", activeId: photo.id, selectedIds: [photo.id] });
    expect(host.querySelector(".folder-root .tree-row--active")?.textContent).toContain("Coast");
    expect(card().querySelector(".asset-card__source")).toBeNull();
    expect(document.activeElement?.getAttribute("title")).toBe(photo.path);
  } finally {
    await act(async () => root.unmount());
    host.remove();
    client.clear();
    await removeLibraryRoot(library);
    useWorkspaceStore.setState(original);
    vi.unstubAllGlobals();
    vi.useRealTimers();
  }
});
