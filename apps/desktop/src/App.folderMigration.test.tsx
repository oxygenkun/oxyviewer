// @vitest-environment jsdom
import { QueryClient, QueryClientProvider } from "@tanstack/react-query";
import { act } from "react";
import { createRoot } from "react-dom/client";
import { expect, it, vi } from "vitest";
import { App } from "./App";
import { listAssets, listFolderMigrations, listLibraryRoots, startFolderMigration } from "@/lib/api";
import { saveFolderOnboarding } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";
import type { FolderMigrationStatus } from "@/generated/contracts";
import type { AssetSummary } from "@/types";

vi.mock("@/lib/api", async (importOriginal) => ({
  ...await importOriginal<typeof import("@/lib/api")>(),
  isTauri: () => true,
  chooseFolder: vi.fn(async () => "/local"),
  listAssets: vi.fn(),
  listLibraryRoots: vi.fn(),
  listFolderMigrations: vi.fn(),
  startFolderMigration: vi.fn(),
  mapFolderMigrationSelection: vi.fn(async (_id, paths: string[]) =>
    paths.map(path => "new-" + path.split("/").at(-1))),
  requestMetadata: vi.fn(async () => []),
  preloadAssetThumbnail: vi.fn(async () => undefined),
}));
vi.mock("@/components/browsing/Thumbnail", () => ({ Thumbnail: () => null }));

it("starts a move from the folder context menu and follows the verified cutover", async () => {
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class {
    observe() {}
    unobserve() {}
    disconnect() {}
  });
  const source = "/card/Trip";
  const destination = "/local/Trip";
  const makeAsset = (folder: string, prefix: string, name: string): AssetSummary => ({
    id: prefix + name, name, path: folder + "/" + name, extension: "jpg", kind: "jpeg",
    sizeBytes: 64, modifiedAtMs: 1, hasSidecar: false,
  });
  let status: FolderMigrationStatus | undefined;
  vi.mocked(listLibraryRoots).mockResolvedValue([source]);
  vi.mocked(listFolderMigrations).mockImplementation(async () => status ? [status] : []);
  vi.mocked(startFolderMigration).mockImplementation(async () => {
    status = {
      id: "1", source, destination, phase: "copying", switched: false, copiedBytes: 100, totalBytes: 200,
      staging: "/local/.oxyviewer-migration-1.partial", recovery: null, detail: null, canRestoreSource: false,
    };
    return status;
  });
  vi.mocked(listAssets).mockImplementation(async (_session, folder) => {
    const actual = folder ?? source;
    const prefix = actual === destination ? "new-" : "old-";
    return { items: ["photo-a.jpg", "photo-b.jpg"].map(name => makeAsset(actual, prefix, name)), total: 2 };
  });
  saveFolderOnboarding("done");
  const initialState = useWorkspaceStore.getState();
  useWorkspaceStore.setState({ locale: "en", view: "grid", search: "photo" });
  const client = new QueryClient({ defaultOptions: { queries: { retry: false } } });
  const host = document.createElement("div");
  document.body.append(host);
  const root = createRoot(host);
  const tick = () => act(async () => { await vi.advanceTimersByTimeAsync(50); });
  const byText = (selector: string, label: string) =>
    [...document.querySelectorAll<HTMLButtonElement>(selector)].find(button => button.textContent?.trim() === label);

  try {
    await act(async () => root.render(<QueryClientProvider client={client}><App /></QueryClientProvider>));
    await tick();
    await tick();
    const row = host.querySelector('[data-root-path="/card/Trip"] .tree-row')!;
    await act(async () => row.dispatchEvent(new MouseEvent("contextmenu", { bubbles: true, cancelable: true })));
    await act(async () => byText('[role="menuitem"]', "Move Folder in Background")!.click());
    expect(document.querySelector('[role="alertdialog"]')?.textContent).toContain(destination);
    await act(async () => byText('[role="alertdialog"] button', "Start Move")!.click());
    await tick();
    expect(startFolderMigration).toHaveBeenCalledWith("demo-" + source, source, "/local");
    expect(host.querySelector("footer")?.textContent).toContain("Copying and verifying files");
    expect(host.querySelector("footer")?.textContent).toContain("50%");
    await act(async () => {
      useWorkspaceStore.getState().select("old-photo-a.jpg");
      useWorkspaceStore.getState().select("old-photo-b.jpg", true);
    });
    expect(host.querySelector(".statusbar__asset-path")?.textContent).toBe(source + "/photo-b.jpg");

    status = { ...status!, phase: "sourceRetained", switched: true, copiedBytes: 200, staging: null,
      recovery: "/card/.oxyviewer-migration-1.source" };
    await act(async () => { await vi.advanceTimersByTimeAsync(700); });
    await tick();
    await tick();
    expect(host.querySelector("footer")?.textContent).toContain("Folder moved. Source backup retained");
    expect(host.querySelector(".statusbar__asset-path")?.textContent).toBe(destination + "/photo-b.jpg");
    expect(useWorkspaceStore.getState()).toMatchObject({
      search: "photo", view: "grid", activeId: "new-photo-b.jpg", selectedIds: ["new-photo-a.jpg", "new-photo-b.jpg"],
    });
    expect(host.querySelector('[data-root-path="/card/Trip"]')).toBeNull();
    expect(host.querySelector('[data-root-path="/local/Trip"]')).toBeTruthy();
  } finally {
    await act(async () => root.unmount());
    client.clear();
    host.remove();
    useWorkspaceStore.setState(initialState);
    localStorage.clear();
    vi.useRealTimers();
    vi.unstubAllGlobals();
  }
});
