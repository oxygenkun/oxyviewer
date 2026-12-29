import { generatedPreview, previewUrl, renewMediaResource } from "@/lib/api";
import { canPreloadBrowserImage, isBrowserImagePreloading, isBrowserImageReady, preloadBrowserImage } from "@/lib/cache/browserImageCache";
import { getFolderThumbnail } from "@/lib/cache/folderThumbnailCache";
import { retainMediaResource } from "@/lib/cache/mediaResourceLease";
import { getImageProjection, noteFullPreload, reuseFullPreload, subscribeImagePath } from "@/lib/projection/imageProjection";
import { imageSourceKey } from "./preview";
import type { AssetSummary, PreviewResult } from "@/types";

/** Wait through RAW's interim camera JPEG before advancing to the next photo. */
function waitForFull(asset: AssetSummary, signal: AbortSignal): Promise<PreviewResult> {
  const sourceRevision = getImageProjection(asset.path, "full")?.sourceRevision;
  return new Promise((resolve, reject) => {
    const cleanup = () => { unsubscribe(); signal.removeEventListener("abort", abort); };
    const abort = () => { cleanup(); reject(signal.reason); };
    const check = () => {
      const record = getImageProjection(asset.path, "full");
      if (!record || record.sourceRevision !== sourceRevision) {
        cleanup();
        reject(new Error("Full decode was invalidated"));
      } else if (record.status === "error") {
        cleanup();
        reject(new Error(record.error ?? "Full decode failed"));
      } else if (record?.result && record.result.satisfaction !== "interim") {
        cleanup();
        resolve(record.result);
      }
    };
    const unsubscribe = subscribeImagePath(asset.path, check);
    signal.addEventListener("abort", abort, { once: true });
    if (signal.aborted) abort();
    else check();
  });
}

// Native Full requests (including interim upgrades) belong to their original
// selection epoch. Only the already leased, current browser source can move.
export function canContinueFullPredecode(asset: AssetSummary, signal: AbortSignal) {
  const url = previewUrl(asset) ?? getImageProjection(asset.path, "full")?.result?.url;
  return !!url && isBrowserImagePreloading(url, signal);
}

export async function predecodeFullImage(asset: AssetSummary, signal: AbortSignal): Promise<void> {
  signal.throwIfAborted();
  const direct = previewUrl(asset);
  if (direct) return preloadBrowserImage(direct, signal);
  const sourceKey = imageSourceKey(asset);
  if (reuseFullPreload(asset.path, sourceKey)) return;
  // JPEG thumbnails describe the upright original. A RAW camera rendition
  // can be smaller than its display geometry, so use the delivered size.
  const original = asset.kind === "jpeg" ? getFolderThumbnail(asset)?.geometry?.displaySize : undefined;
  if (!canPreloadBrowserImage(original)) {
    // Already-resident pixels still need their usual source and lease checks.
    const current = getImageProjection(asset.path, "full");
    const cached = current?.result;
    if (current?.status !== "ready" || cached?.renderLevel !== "full" || cached.satisfaction === "interim"
      || !cached.url || !isBrowserImageReady(cached.url)) return;
  }
  let result = await generatedPreview(asset, "full", signal, "preload");
  if (result?.satisfaction === "interim") result = await waitForFull(asset, signal);
  signal.throwIfAborted();
  if (!result?.url) throw new Error("Full decode returned no image");
  const id = result.resource?.resourceId;
  const release = id ? retainMediaResource(id) : undefined;
  let completed = false;
  try {
    // Keep the normal release history even when we can skip renewal. A
    // resident image takes no additional space and may itself be protected.
    if (!isBrowserImageReady(result.url) && !canPreloadBrowserImage(result)) return;
    if (id && !await renewMediaResource(id)) throw new Error("Full image resource expired");
    signal.throwIfAborted();
    const current = getImageProjection(asset.path, "full");
    if (current?.result?.url !== result.url) return;
    await preloadBrowserImage(result.url, signal, id, result);
    completed = !signal.aborted && current === getImageProjection(asset.path, "full");
  } finally {
    if (id) noteFullPreload(asset.path, id, completed ? sourceKey : undefined);
    release?.();
  }
}
