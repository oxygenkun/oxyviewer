// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { collapseDirectoryTree, setDirectoryExpanded } from "@/lib/api";
import { directoryTreePlaceholder } from "@/lib/projection/directoryTreeProjection";
import type { FolderSession } from "@/types";
import { Sidebar } from "./Sidebar";

vi.mock("@/lib/api", () => ({
  checkForUpdates: vi.fn(),
  collapseDirectoryTree: vi.fn(),
  setDirectoryExpanded: vi.fn(),
}));

const session: FolderSession = {
  id: "root", rootPath: "/photos", displayName: "photos", openedAtMs: 1, deletionMode: "trash",
};
const other = { ...session, id: "other", rootPath: "/other" };
let client: QueryClient;
let root: Root;
let host: HTMLDivElement;

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.useFakeTimers();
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

async function show(loading: boolean, active = session) {
  const noop = vi.fn();
  await act(async () => root.render(
    <QueryClientProvider client={client}>
      <Sidebar mode="browse" tagPanel={null} sessions={[session, other]} activeSession={active}
        currentPath={active.rootPath} rootPageLoading={loading} onModeChange={noop}
        onRetryRoot={noop} onRemoveRoot={noop} onRelocateRoot={noop} onOpen={noop}
        onNavigate={noop} onRemove={noop} onTrashFolder={noop} onCopyFolderPath={noop}
        onOpenInFileManager={noop} onRefresh={noop} isRefreshing={false} onSettings={noop}
        folderSort="import" onFolderSortChange={noop} folderDragEnabled={false}
        onFolderDragEnabledChange={noop} onReorderFolders={noop} t={key => key} />
    </QueryClientProvider>,
  ));
}

async function frame() {
  await act(async () => vi.advanceTimersByTimeAsync(16));
}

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
