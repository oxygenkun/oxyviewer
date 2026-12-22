// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { collapseDirectoryTree, searchDirectories, setDirectoryExpanded } from "@/lib/api";
import { directoryTreePlaceholder } from "@/lib/projection/directoryTreeProjection";
import type { DirectorySearchResult, FolderSession } from "@/types";
import { Sidebar } from "./Sidebar";

vi.mock("@/lib/api", () => ({
  checkForUpdates: vi.fn(),
  collapseDirectoryTree: vi.fn(),
  searchDirectories: vi.fn(),
  setDirectoryExpanded: vi.fn(),
}));

const session: FolderSession = {
  id: "root", rootPath: "/photos", displayName: "photos", openedAtMs: 1, deletionMode: "trash",
};
const other = { ...session, id: "other", rootPath: "/other", displayName: "other" };
const retrySearch = vi.fn<(session: FolderSession) => Promise<void>>();
const navigate = vi.fn();
let client: QueryClient;
let root: Root;
let host: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
  vi.mocked(searchDirectories).mockReset();
  retrySearch.mockReset();
  host = document.createElement("div");
  document.body.append(host);
  root = createRoot(host);
  client = new QueryClient();
  for (const folder of [session, other]) {
    client.setQueryData(["directory-tree", folder.id], directoryTreePlaceholder(folder));
  }
  const tree = async (id: string) => directoryTreePlaceholder(id === session.id ? session : other);
  vi.mocked(setDirectoryExpanded).mockImplementation(tree);
  vi.mocked(collapseDirectoryTree).mockImplementation(tree);
});

afterEach(async () => {
  await act(async () => root.unmount());
  client.clear();
  host.remove();
  vi.useRealTimers();
  vi.clearAllMocks();
  vi.unstubAllGlobals();
});

async function show(loading: boolean, active = session, currentPath = active.rootPath) {
  const noop = vi.fn();
  await act(async () => root.render(
    <QueryClientProvider client={client}>
      <Sidebar mode="browse" tagPanel={null} sessions={[session, other]} activeSession={active}
        currentPath={currentPath} rootPageLoading={loading} onModeChange={noop}
        onRetryRoot={noop} onRemoveRoot={noop} onRelocateRoot={noop} onOpen={noop}
        onNavigate={navigate} onRemove={noop} onTrashFolder={noop} onCopyFolderPath={noop}
        onOpenInFileManager={noop} onRefresh={noop} onRetrySearch={retrySearch} isRefreshing={false} onSettings={noop}
        folderSort="import" onFolderSortChange={noop} folderDragEnabled={false}
        onFolderDragEnabledChange={noop} onReorderFolders={noop} t={key => key} />
    </QueryClientProvider>,
  ));
}

async function frame() {
  await act(async () => vi.advanceTimersByTimeAsync(16));
}

function result(status: DirectorySearchResult["status"], ...names: string[]): DirectorySearchResult {
  return {
    status, error: status === "failed" ? "Access denied" : null,
    matches: names.map(name => ({
      directory: { path: `/photos/${name}`, name, hasChildren: false }, ancestors: [],
    })),
  };
}

async function typeSearch(value: string) {
  const input = host.querySelector("input")!;
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(input, value);
    input.dispatchEvent(new Event("input", { bubbles: true }));
  });
}

async function startSearch() {
  await show(true);
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="searchFolders"]')!.click());
  await typeSearch("trip");
  expect(searchDirectories).not.toHaveBeenCalled();
  await act(async () => vi.advanceTimersByTimeAsync(180));
  await frame();
}

async function press(key: string, isComposing = false) {
  await act(async () => {
    document.activeElement!.dispatchEvent(new KeyboardEvent("keydown", {
      key, isComposing, bubbles: true, cancelable: true,
    }));
  });
}

it("keeps the filtered tree across clicks and Enter until Escape on a result", async () => {
  vi.mocked(searchDirectories)
    .mockResolvedValueOnce(result("complete", "Trip B", "Trip A"))
    .mockResolvedValueOnce(result("complete"));
  await startSearch();
  const input = host.querySelector("input")!;
  const matches = host.querySelectorAll<HTMLButtonElement>(".tree-row--match .tree-row__main");
  await act(async () => matches[1].click());
  expect(navigate).toHaveBeenCalledExactlyOnceWith(session, "/photos/Trip B");
  await show(false, session, "/photos/Trip B");
  expect(host.querySelector(".tree-row--active")?.textContent).toBe("Trip B");
  expect(host.querySelector("input")).toBe(input);
  expect(input.value).toBe("trip");
  input.focus();
  await press("Enter", true);
  expect(navigate).toHaveBeenCalledTimes(1);
  await press("Enter");
  expect(navigate).toHaveBeenLastCalledWith(session, "/photos/Trip A");
  await show(false, session, "/photos/Trip A");
  expect(document.activeElement).toBe(matches[0]);
  expect(host.querySelectorAll(".tree-row--match")).toHaveLength(2);
  expect(input.value).toBe("trip");
  await press("Escape");
  expect(host.querySelector("input")).toBeNull();
  expect(host.querySelector(".folder-search__results")).toBeNull();
});

it("ignores Enter while the new query is pending and closes search with the X button", async () => {
  vi.mocked(searchDirectories).mockResolvedValue(result("complete", "Trip A"));
  await startSearch();
  await typeSearch("different");
  await press("Enter");
  expect(navigate).not.toHaveBeenCalled();
  await act(async () => host.querySelector<HTMLButtonElement>('[title="closeFolderSearch"]')!.click());
  expect(host.querySelector("input")).toBeNull();
  expect(host.querySelector(".folder-search__results")).toBeNull();
});

it("shows partial results while another root is pending and only polls the unfinished index", async () => {
  let complete!: (value: DirectorySearchResult) => void;
  let publish!: (value: DirectorySearchResult) => void;
  vi.mocked(searchDirectories)
    .mockResolvedValueOnce(result("indexing", "Trip A"))
    .mockReturnValueOnce(new Promise(resolve => { complete = resolve; }))
    .mockReturnValueOnce(new Promise(resolve => { publish = resolve; }));
  await startSearch();
  expect(host.textContent).toContain("Trip A");
  expect(host.textContent).toContain("searchingFolders");
  await act(async () => complete(result("complete")));
  await frame();
  expect(host.textContent).toContain("folderIndexing");
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(3);
  expect(searchDirectories).toHaveBeenLastCalledWith("root", "trip");
  expect(host.textContent).toContain("Trip A");
  await act(async () => publish(result("complete", "Trip A", "Trip B")));
  await frame();
  expect(host.textContent).toContain("Trip B");
  expect(host.textContent).not.toContain("folderIndexing");
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(3);
});

it("keeps failed index matches, stops polling, and retries only the affected root", async () => {
  vi.mocked(searchDirectories)
    .mockResolvedValueOnce(result("complete"))
    .mockResolvedValueOnce(result("failed", "Trip C"))
    .mockResolvedValueOnce(result("complete"));
  retrySearch.mockImplementation(folder => client.invalidateQueries({ queryKey: ["directory-search", folder.id] }));
  await startSearch();
  expect(host.textContent).toContain("Trip C");
  expect(host.textContent).toContain("other · folderIndexFailed");
  expect(host.textContent).toContain("Access denied");
  expect(host.textContent).not.toContain("noMatchingFolders");
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(2);
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="retry · /other"]')!.click());
  await frame();
  expect(retrySearch).toHaveBeenCalledExactlyOnceWith(other);
  expect(searchDirectories).toHaveBeenLastCalledWith("other", "trip");
  expect(host.textContent).toContain("noMatchingFolders");
  expect(host.textContent).not.toContain("folderIndexFailed");
});

it("preserves the previous batch on IPC failure and retries the query without a rescan", async () => {
  vi.mocked(searchDirectories)
    .mockResolvedValueOnce(result("indexing", "Trip A"))
    .mockResolvedValueOnce(result("complete"))
    .mockRejectedValueOnce(new Error("Unavailable"))
    .mockResolvedValueOnce(result("complete", "Trip B"));
  await startSearch();
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(3);
  expect(host.textContent).toContain("Trip A");
  expect(host.textContent).toContain("folderSearchFailed");
  expect(host.textContent).toContain("Unavailable");
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="retry · /photos"]')!.click());
  await frame();
  expect(host.textContent).toContain("Trip B");
  expect(retrySearch).not.toHaveBeenCalled();
});

it("stops observing immediately on clear and rejects a late batch for a repeated term", async () => {
  let late!: (value: DirectorySearchResult) => void;
  vi.mocked(searchDirectories)
    .mockReturnValueOnce(new Promise(resolve => { late = resolve; }))
    .mockResolvedValueOnce(result("indexing"))
    .mockResolvedValue(result("complete", "Trip B"));
  await startSearch();
  await typeSearch("");
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(2);
  await typeSearch("trip");
  await act(async () => vi.advanceTimersByTimeAsync(180));
  await frame();
  await act(async () => late(result("complete", "Trip A")));
  await frame();
  expect(host.textContent).toContain("Trip B");
  expect(host.textContent).not.toContain("Trip A");
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="searchFolders"]')!.click());
  await act(async () => vi.advanceTimersByTimeAsync(3100));
  expect(searchDirectories).toHaveBeenCalledTimes(3);
});

it("yields a paint after the first root page settles and initializes only once", async () => {
  await show(true);
  await frame(); await frame();
  expect(setDirectoryExpanded).not.toHaveBeenCalled();
  await show(false);
  await frame();
  expect(setDirectoryExpanded).not.toHaveBeenCalled();
  await frame();
  await show(true); await show(false);
  await frame(); await frame();
  expect(setDirectoryExpanded).toHaveBeenCalledExactlyOnceWith("root", "/photos", true);
});

it("drops a pending expansion after switching roots", async () => {
  await show(false);
  await frame();
  await show(true, other);
  await frame(); await frame();
  expect(setDirectoryExpanded).not.toHaveBeenCalled();
});

it("honors manual expansion during loading and collapse before the deferred frame", async () => {
  await show(true);
  await act(async () => host.querySelector<HTMLButtonElement>(".tree-row__toggle")!.click());
  expect(setDirectoryExpanded).toHaveBeenCalledExactlyOnceWith("root", "/photos", true);
  await show(false, other);
  await frame();
  await act(async () => host.querySelector<HTMLButtonElement>('[aria-label="collapseAllFolders"]')!.click());
  await frame(); await frame();
  expect(collapseDirectoryTree).toHaveBeenCalledWith("other");
  expect(setDirectoryExpanded).toHaveBeenCalledTimes(1);
});
