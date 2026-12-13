import { addLibraryRoot, getTagScanStatus, isTauri, startTagScan } from "@/lib/api";
import { findMark, perfMark, perfSnapshot } from "@/lib/diagnostics/perfProbe";
import { translate } from "@/lib/i18n";
import { useWorkspaceStore } from "@/store";

const grid = () => document.querySelector<HTMLElement>(".workspace--tags .asset-scroll");
const folderCards = () => [...document.querySelectorAll<HTMLButtonElement>(".workspace--tags .tag-folder-card")];
const photoCards = () => [...document.querySelectorAll<HTMLButtonElement>(".workspace--tags .asset-card[data-grid-key]:not(.tag-folder-card)")];

export async function runTagBrowseStress(root: string, signal: AbortSignal) {
  const afterPaint = () => new Promise<void>((resolve) => requestAnimationFrame(() => requestAnimationFrame(() => resolve())));
  async function waitFor<T>(read: () => T | null | undefined | false | Promise<T | null | undefined | false>): Promise<T> {
    while (!signal.aborted) {
      const value = await read();
      if (value) return value;
      await new Promise<void>((resolve) => window.setTimeout(resolve, 30));
    }
    throw new Error("tag browser scenario ended before the expected view appeared");
  }

  if (!isTauri()) throw new Error("tag browser performance requires a native WebView");
  await waitFor(() => findMark("harness:first-page-painted"));
  await addLibraryRoot(root);
  await startTagScan(root);
  const complete = await waitFor(async () => {
    const status = await getTagScanStatus();
    return !status.running && status.processed > 0 && status;
  });
  perfMark("tags:fixture-scanned", { processed: complete.processed, failed: complete.failed });

  const state = useWorkspaceStore.getState();
  perfMark("tags:home-requested");
  state.setSidebarMode("tags");
  const home = await waitFor(() => folderCards().find((button) => button.title === root));
  await afterPaint();
  perfMark("tags:home-painted", { cardsInViewport: folderCards().length });

  perfMark("tags:mixed-requested");
  home.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  await waitFor(() => folderCards().length > 0 && photoCards().length >= 2);
  await afterPaint();
  perfMark("tags:mixed-painted");

  const scroll = await waitFor(grid);
  await waitFor(() => scroll.scrollHeight > scroll.clientHeight);
  const initialKeys = new Set(photoCards().map((card) => card.dataset.gridKey));
  perfMark("tags:scroll-requested");
  scroll.scrollTop = scroll.scrollHeight - scroll.clientHeight;
  await waitFor(() => photoCards().some((card) => !initialKeys.has(card.dataset.gridKey) &&
    Array.from(card.querySelectorAll("img")).some((image) => image.complete && image.naturalWidth > 0)));
  await afterPaint();
  perfMark("tags:scroll-ready");

  scroll.scrollTop = 0;
  await waitFor(() => photoCards().some((card) => initialKeys.has(card.dataset.gridKey)));
  const [first, second] = photoCards();
  const firstName = first?.querySelector(".asset-card__name")?.textContent;
  const secondName = second?.querySelector(".asset-card__name")?.textContent;
  if (!first || !firstName || !secondName || !second?.dataset.gridKey) throw new Error("tag fixture needs two direct matching photos");
  await startTagScan(root);
  const openedAt = performance.now();
  perfMark("tags:loupe-requested", { assetName: firstName });
  first.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  await waitFor(() => tagLoupeImageReady(firstName, openedAt));
  perfMark("tags:loupe-first-ready");
  const scanRunning = (await getTagScanStatus()).running;
  const switchTime = performance.now();
  perfMark("tags:loupe-switch", { assetName: secondName, scanRunning });
  state.select(second.dataset.gridKey);
  await waitFor(() => tagLoupeImageReady(secondName, switchTime));
  perfMark("tags:loupe-ready", { assetName: secondName, scanRunning });

  const selectLayout = async (key: "tagFolderTree" | "tagFolderFlat") => {
    const trigger = await waitFor(() => document.querySelector<HTMLButtonElement>(".tag-folder-layout"));
    const label = translate(useWorkspaceStore.getState().locale, key);
    if (trigger.textContent === label) return;
    trigger.focus();
    trigger.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowDown", bubbles: true, cancelable: true }));
    const item = await waitFor(() => {
      const menu = document.getElementById(trigger.getAttribute("aria-controls") ?? "");
      return Array.from(menu?.querySelectorAll<HTMLElement>('[role="menuitemradio"]') ?? [])
        .find((option) => option.textContent === label);
    });
    item.click();
  };
  await selectLayout("tagFolderTree");
  const treeRoot = await waitFor(() => folderCards().length === 1 && folderCards().find((button) => button.title === root));
  treeRoot.dispatchEvent(new MouseEvent("dblclick", { bubbles: true }));
  await waitFor(() => folderCards().length > 0 && photoCards().length >= 2);
  await selectLayout("tagFolderFlat");
  await waitFor(() => folderCards().length > 1 && folderCards().some((button) => button.title === root));
  perfMark("tags:directory-layouts-ready");
  perfMark("resource:stress-complete");
}


function tagLoupeImageReady(name: string, after: number) {
  return perfSnapshot().some((mark) => mark.t >= after && mark.name === "image:loaded" &&
    mark.detail?.assetName === name && mark.detail.large === true);
}
