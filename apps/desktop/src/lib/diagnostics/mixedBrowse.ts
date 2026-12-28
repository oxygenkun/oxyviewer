import { addLibraryRoot, getTagScanStatus, startTagScan } from "@/lib/api";
import { invoke } from "@/lib/desktopInvoke";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";
import { runEarlyZoomProbe } from "./loupeZoomProbe";
import { onPerfMark, perfMark } from "./perfProbe";
import { exerciseVideoPlayback } from "./videoPlayback";

async function progress(stage: string, signal: AbortSignal) {
  signal.throwIfAborted();
  const [tags, snapshot] = await Promise.all([getTagScanStatus(), invoke("get_debug_queue_snapshot")]);
  signal.throwIfAborted();
  const index = snapshot.queues.find(q => q.name === "libraryIndex");
  if (!index) throw new Error("Missing library index queue");
  const stale = snapshot.staleQueues.includes(index.name);
  const indexing = index.pending.length > 0 || index.active.length > 0;
  perfMark("mixed:progress", { stage, ...tags, stale, indexing });
  if (tags.cancelled || tags.failed) throw new Error("Background tag scan failed");
  return !stale && !indexing && !tags.running && tags.processed > 0;
}

async function play(video: AssetSummary, signal: AbortSignal) {
  signal.throwIfAborted();
  const stop = exerciseVideoPlayback(video.name);
  try {
    await new Promise<void>((resolve, reject) => {
      const abort = () => { unsubscribe(); reject(signal.reason); };
      const unsubscribe = onPerfMark(({ name, detail }) => {
        if (name === "video:closed" && detail?.assetName === video.name) {
          signal.removeEventListener("abort", abort);
          unsubscribe();
          resolve();
        }
      });
      signal.addEventListener("abort", abort, { once: true });
      perfMark("mixed:video");
      useWorkspaceStore.getState().select(video.id);
    });
  } finally {
    stop();
  }
}

/** Same photos, delays and playback in both fresh profiles. Only the loaded run adds work. */
export async function runMixedBrowse(
  root: string, assets: readonly AssetSummary[], signal: AbortSignal, mode: "mixed-browse" | "mixed-control",
) {
  const photos = assets.filter(asset => asset.kind !== "video").slice(0, 30);
  const video = assets.find(asset => asset.kind === "video" && asset.name === "playback.y4m");
  if (photos.length !== 30 || !video) throw new Error("Expected 30 photos and playback.y4m");
  signal.throwIfAborted();
  if (mode === "mixed-browse") {
    await addLibraryRoot(root);
    signal.throwIfAborted();
    await startTagScan(root);
  }
  await progress("start", signal);
  await runEarlyZoomProbe(photos.slice(0, 4), signal, "loupe-early");
  await progress("before-video", signal);
  await play(video, signal);
  await progress("after-video", signal);
  await runEarlyZoomProbe(photos.slice(4), signal, "loupe-early", 4);
  const drained = await progress("after-zoom", signal);
  if (mode === "mixed-browse" && !drained) {
    do {
      await new Promise(resolve => setTimeout(resolve, 250));
    } while (!await progress("draining", signal));
  }
  perfMark("resource:stress-complete", { mode });
}
