import { getBrowserImageStats } from "@/lib/cache/browserImageCache";
import { getMediaResourceStats } from "@/lib/api";
import { invoke } from "../desktopInvoke";
import { getFolderThumbnail, getFolderThumbnailStats } from "@/lib/cache/folderThumbnailCache";
import { perfMark, perfSnapshot } from "./perfProbe";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";

/** Explicit isolated desktop scenario; default retains the 1,100-file stress case. */
export async function runFolderThumbnailProbe(assets: () => AssetSummary[], signal: AbortSignal, expectedAssets = 1100): Promise<void> {
  const wait = (ms: number) => new Promise<void>((resolve, reject) => {
    signal.throwIfAborted();
    const abort = () => { clearTimeout(timer); reject(signal.reason); };
    const timer = window.setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
  useWorkspaceStore.setState({ view: "grid", inspectorOpen: false, leftPanelOpen: false });
  const started = performance.now();
  let sampling = true;
  const sampleQueues = async () => {
    while (sampling && !signal.aborted) {
      const requestedAt = performance.now();
      try {
        const snapshot = await invoke("get_debug_queue_snapshot");
        perfMark("folder-thumbnails:queue-snapshot", {
          elapsedMs: performance.now() - requestedAt,
          workerWaitMicros: snapshot.workerWaitMicros,
          collectionMicros: snapshot.collectionMicros,
          staleQueues: snapshot.staleQueues,
        });
      } catch (error) {
        perfMark("folder-thumbnails:queue-snapshot-error", { message: String(error) });
        return;
      }
      await wait(250);
    }
  };
  const sampler = sampleQueues().catch(() => undefined);
  try {
    for (;;) {
      const files = assets();
      if (files.length >= expectedAssets && files.every((asset) => getFolderThumbnail(asset))) break;
      if (performance.now() - started > 150_000) {
        throw new Error(`Folder warming timed out: ${getFolderThumbnailStats().count}/${files.length}`);
      }
      await wait(100);
    }
  } finally {
    sampling = false;
    await sampler;
  }
  const retained = getFolderThumbnailStats();
  if (retained.unavailable) throw new Error(`Invalid retained thumbnails: ${retained.unavailable}`);
  perfMark("folder-thumbnails:warmed", { ...retained, browserImages: getBrowserImageStats(), elapsedMs: performance.now() - started });
  const before = perfSnapshot().filter((mark) => mark.name === "preview:queued").length;
  const waits: number[] = [];
  for (const fraction of [1, 0, 0.5, 0]) {
    const scroller = document.querySelector<HTMLElement>(".asset-scroll");
    if (!scroller) throw new Error("Grid scroll surface missing");
    const jumpedAt = performance.now();
    scroller.scrollTop = (scroller.scrollHeight - scroller.clientHeight) * fraction;
    scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
    // Let virtual mounts reflect this destination before checking their pixels.
    await wait(40);
    let ready = false;
    for (let attempt = 0; attempt < 100; attempt++) {
      const viewport = scroller.getBoundingClientRect();
      const cards = [...scroller.querySelectorAll<HTMLElement>(".asset-card")].filter((card) => {
        const bounds = card.getBoundingClientRect();
        return bounds.bottom > viewport.top && bounds.top < viewport.bottom;
      });
      if (cards.length && cards.every((card) => {
        const image = card.querySelector<HTMLImageElement>(".thumbnail img:not(.thumbnail__pending-image)");
        return image?.src.startsWith("blob:") && image.complete && image.naturalWidth > 0;
      })) {
        ready = true;
        waits.push(performance.now() - jumpedAt);
        perfMark("folder-thumbnails:viewport-ready", { fraction, count: cards.length, elapsedMs: waits.at(-1) });
        break;
      }
      await wait(20);
    }
    if (!ready) throw new Error(`Cached grid did not paint at ${fraction}`);
  }
  const after = perfSnapshot().filter((mark) => mark.name === "preview:queued").length;
  if (after !== before) throw new Error(`Warm grid issued ${after - before} native preview requests`);
  const stats = await getMediaResourceStats();
  if (!stats || stats.peakEntries > stats.maxEntries || stats.peakEncodedBytes > stats.maxEncodedBytes) {
    throw new Error("Native resource budget was exceeded");
  }
  const final = getFolderThumbnailStats();
  if (final.unavailable || final.count !== retained.count || !getFolderThumbnail(assets()[0])) {
    throw new Error("Folder thumbnails were evicted during scrolling");
  }
  perfMark("resource:stress-complete", {
    mode: "folder-thumbnails", ...final, browserImages: getBrowserImageStats(), viewportWaitsMs: waits,
    nativeRequestsOnWarmScroll: after - before, native: stats,
  });
}

/** Switch with production open/clear semantics while old thumbnail loads can still finish. */
export async function runFolderSwitchProbe(
  root: string, open: (path: string) => Promise<void>, assets: () => AssetSummary[], signal: AbortSignal,
): Promise<void> {
  const wait = (ms: number) => new Promise<void>(resolve => setTimeout(resolve, ms));
  const separator = root.includes("\\") ? "\\" : "/";
  let previous: AssetSummary | undefined;
  let previousUrl: string | undefined;
  for (let step = 0; step <= 20; step++) {
    signal.throwIfAborted();
    const start = performance.now();
    if (step) await open(root + separator + step);
    for (;;) {
      signal.throwIfAborted();
      const current = assets();
      const first = current[0];
      const retained = getFolderThumbnailStats();
      const thumb = first && getFolderThumbnail(first);
      const drawn = [...document.querySelectorAll<HTMLImageElement>(
        ".asset-card .thumbnail img:not(.thumbnail__pending-image)",
      )].filter(image => image.complete && image.naturalWidth);
      const ready = thumb && drawn.some(image => image.src === thumb.url);
      if (ready && first.name.startsWith(`set-${step}-`)
        && (step < 20 || current.length === 96 && current.every(asset => getFolderThumbnail(asset)))) {
        if (previous && (getFolderThumbnail(previous) || drawn.some(image => image.src === previousUrl))) {
          throw new Error(`Old folder thumbnail survived switch ${step}`);
        }
        if (retained.unavailable || retained.count > current.length) throw new Error(`Stale thumbnails at switch ${step}`);
        previous = first;
        previousUrl = thumb.url;
        perfMark("folder-switch:ready", { step, browserImages: getBrowserImageStats(), elapsedMs: performance.now() - start, ...retained });
        break;
      }
      if (performance.now() - start > 15_000) throw new Error(`Switch ${step} never painted its own image`);
      await wait(20);
    }
  }
  perfMark("folder-switch:settling");
  // Allow the 5 s publication grace and one UI heartbeat, as in grid stress.
  const deadline = performance.now() + 11_000;
  let native = await getMediaResourceStats();
  while (native && (native.uiLeased || native.readLeased) && performance.now() < deadline) {
    signal.throwIfAborted();
    await wait(250);
    native = await getMediaResourceStats();
  }
  const retained = getFolderThumbnailStats();
  if (!native || native.uiLeased || native.readLeased || retained.unavailable || retained.retiringUrls || retained.count !== 96) {
    throw new Error(`Folder switch did not settle: ${JSON.stringify({ native, retained })}`);
  }
  perfMark("resource:stress-complete", {
    mode: "folder-switch", ...retained, browserImages: getBrowserImageStats(), native,
  });
}
