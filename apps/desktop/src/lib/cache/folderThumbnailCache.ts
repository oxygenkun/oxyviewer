import { useCallback, useSyncExternalStore } from "react";
import type { AssetSummary, PreviewGeometry } from "@/types";
import { validPreviewGeometry } from "@/lib/preview/previewGeometry";
import { perfMark } from "@/lib/diagnostics/perfProbe";

export const FOLDER_THUMBNAIL_MAX_EDGE = 512;
const FOLDER_THUMBNAIL_MAX_BYTES = 2 * 1024 * 1024;

export interface FolderThumbnail {
  assetKey: string;
  // Identity only. The transfer owns release of this immutable source.
  copiedFrom?: string;
  encodedBytes: number;
  url: string;
  width: number;
  height: number;
  geometry?: PreviewGeometry;
  // Own browser pixels and a Blob URL, not an expiring native resource lease.
  image: HTMLImageElement;
}

const thumbnails = new Map<string, FolderThumbnail>();
interface PendingLoad { promise: Promise<void>; controller: AbortController; consumers: number }
interface PendingSource {
  key: string;
  load?: PendingLoad;
  retention?: Promise<FolderThumbnail | undefined>;
}
const pending = new Map<string, PendingSource>();

// Claim the path before the first await. Comparing object identity also fences
// an old fetch when undo restores the same path, timestamp and size.
function claim(path: string, key: string): PendingSource {
  const current = pending.get(path);
  if (current?.key === key) return current;
  const source = { key };
  pending.set(path, source);
  current?.load?.controller.abort();
  return source;
}

function forgetIdle(path: string, source: PendingSource) {
  if (!source.load && !source.retention && pending.get(path) === source) pending.delete(path);
}

const listeners = new Map<string, Set<() => void>>();
const resetListeners = new Set<() => void>();
const invalidationListeners = new Set<(path?: string) => void>();
let generation = 0;

/** A reset invalidates every path at once. First-time retention is not an invalidation. */
export function onFolderThumbnailInvalidated(listener: (path?: string) => void) {
  invalidationListeners.add(listener);
  return () => { invalidationListeners.delete(listener); };
}

export const folderThumbnailKey = (asset: AssetSummary) =>
  `${asset.path}\0${asset.modifiedAtMs}\0${asset.sizeBytes}`;

export function getFolderThumbnail(asset: AssetSummary): FolderThumbnail | undefined {
  const thumbnail = thumbnails.get(asset.path);
  return thumbnail?.assetKey === folderThumbnailKey(asset) ? thumbnail : undefined;
}

export function useFolderThumbnail(asset: AssetSummary): FolderThumbnail | undefined {
  const subscribe = useCallback((listener: () => void) => {
    let subscribers = listeners.get(asset.path);
    if (!subscribers) listeners.set(asset.path, subscribers = new Set());
    subscribers.add(listener);
    return () => {
      subscribers.delete(listener);
      if (!subscribers.size) listeners.delete(asset.path);
    };
  }, [asset.path]);
  return useSyncExternalStore(subscribe, () => getFolderThumbnail(asset));
}

export const getFolderThumbnailGeneration = () => generation;
export function getFolderThumbnailStats() {
  let decodedBytes = 0;
  let encodedBytes = 0;
  let unavailable = 0;
  for (const { width, height, encodedBytes: size, image, url } of thumbnails.values()) {
    decodedBytes += width * height * 4;
    encodedBytes += size;
    if (!image.complete || image.naturalWidth !== width || image.naturalHeight !== height || image.src !== url) {
      unavailable++;
    }
  }
  return { count: thumbnails.size, decodedBytes, encodedBytes, unavailable, generation };
}
const subscribeResets = (listener: () => void) => {
  resetListeners.add(listener);
  return () => { resetListeners.delete(listener); };
};
export function useFolderThumbnailGeneration(): number {
  return useSyncExternalStore(subscribeResets, getFolderThumbnailGeneration);
}

function release(thumbnail: FolderThumbnail): void {
  thumbnail.image.src = "";
  URL.revokeObjectURL(thumbnail.url);
}

/** Directory/source invalidation also fences image loads still in flight. */
export function clearFolderThumbnails(): void {
  generation += 1;
  const paths = [...thumbnails.keys()];
  for (const thumbnail of thumbnails.values()) release(thumbnail);
  thumbnails.clear();
  for (const source of pending.values()) source.load?.controller.abort();
  pending.clear();
  invalidationListeners.forEach(listener => listener());
  for (const path of paths) listeners.get(path)?.forEach((listener) => listener());
  resetListeners.forEach((listener) => listener());
}

export function discardFolderThumbnail(path: string): void {
  const thumbnail = thumbnails.get(path);
  if (thumbnail) release(thumbnail);
  thumbnails.delete(path);
  const source = pending.get(path);
  pending.delete(path);
  source?.load?.controller.abort();
  if (thumbnail) invalidationListeners.forEach(listener => listener(path));
  listeners.get(path)?.forEach((listener) => listener());
}

function loadImage(url: string, signal?: AbortSignal): Promise<HTMLImageElement> {
  return new Promise((resolve, reject) => {
    if (signal?.aborted) { reject(signal.reason); return; }
    const image = new Image();
    // Native media responses permit CORS; snapshots must remain origin-clean.
    image.crossOrigin = "anonymous";
    const cleanup = () => {
      image.onload = null;
      image.onerror = null;
      signal?.removeEventListener("abort", abort);
    };
    const abort = () => {
      cleanup();
      image.src = "";
      reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    };
    image.onload = () => {
      void image.decode().then(() => {
        if (signal?.aborted) return;
        cleanup();
        resolve(image);
      }, error => {
        cleanup();
        image.src = "";
        reject(error);
      });
    };
    image.onerror = () => {
      cleanup();
      image.src = "";
      reject(new Error("Failed to load folder thumbnail"));
    };
    signal?.addEventListener("abort", abort, { once: true });
    image.src = url;
  });
}

/** Retain all current-folder thumbnails; full-size browser images use their own LRU. */
export function retainFolderThumbnail(
  asset: AssetSummary,
  image: HTMLImageElement,
  geometry?: PreviewGeometry,
  expectedGeneration = generation,
  encoded?: Blob,
  copiedFrom?: string,
): Promise<FolderThumbnail | undefined> {
  if (expectedGeneration !== generation) return Promise.resolve(undefined);
  const cached = getFolderThumbnail(asset);
  if (cached) return Promise.resolve(cached);
  const key = folderThumbnailKey(asset);
  const source = claim(asset.path, key);
  if (source.retention) return source.retention;
  const retain = async () => {
    const original = { width: image.naturalWidth, height: image.naturalHeight };
    if (!original.width || !original.height) return undefined;
    if (Math.max(original.width, original.height) > FOLDER_THUMBNAIL_MAX_EDGE) {
      throw new Error("Native thumbnail exceeds the 512-pixel delivery bound");
    }
    const { width, height } = original;
    let url: string;
    let retained: HTMLImageElement;
    let encodedBytes: number;
    if (encoded) {
      if (encoded.size > FOLDER_THUMBNAIL_MAX_BYTES) throw new Error("Native thumbnail exceeds the encoded byte limit");
      // The preload owns this Blob URL. Transfer its already decoded image,
      // preserving the browser's color/orientation handling without re-encoding.
      encodedBytes = encoded.size;
      url = image.src;
      retained = image;
    } else {
      const response = await fetch(image.currentSrc || image.src);
      if (!response.ok) throw new Error(`Folder thumbnail fetch failed: ${response.status}`);
      const blob = await response.blob();
      if (blob.size > FOLDER_THUMBNAIL_MAX_BYTES) throw new Error("Native thumbnail exceeds the encoded byte limit");
      if (pending.get(asset.path) !== source) return undefined;
      encodedBytes = blob.size;
      url = URL.createObjectURL(blob);
      try { retained = await loadImage(url); }
      catch (error) { URL.revokeObjectURL(url); throw error; }
    }
    if (pending.get(asset.path) !== source) {
      retained.src = "";
      URL.revokeObjectURL(url);
      return undefined;
    }
    const thumbnail: FolderThumbnail = {
      assetKey: key, url, width, height, encodedBytes, image: retained,
      copiedFrom: copiedFrom?.startsWith("data:") ? undefined : copiedFrom,
      geometry: validPreviewGeometry(geometry, original),
    };
    const previous = thumbnails.get(asset.path);
    if (previous) release(previous);
    thumbnails.set(asset.path, thumbnail);
    if (previous) invalidationListeners.forEach(listener => listener(asset.path));
    perfMark("thumbnail:retained", { assetName: asset.name, width, height, count: thumbnails.size });
    listeners.get(asset.path)?.forEach((listener) => listener());
    return thumbnail;
  };
  source.retention = retain().finally(() => {
    source.retention = undefined;
    forgetIdle(asset.path, source);
  });
  return source.retention;
}

async function loadFolderThumbnail(
  asset: AssetSummary,
  url: string,
  geometry?: PreviewGeometry,
  signal?: AbortSignal,
  expectedGeneration = generation,
): Promise<void> {
  signal?.throwIfAborted();
  if (expectedGeneration !== generation || getFolderThumbnail(asset)) return;
  const response = await fetch(url, { signal });
  if (!response.ok) throw new Error(`Folder thumbnail fetch failed: ${response.status}`);
  const blob = await response.blob();
  if (blob.size > FOLDER_THUMBNAIL_MAX_BYTES) throw new Error("Native thumbnail exceeds the encoded byte limit");
  signal?.throwIfAborted();
  if (expectedGeneration !== generation) return;
  const ownedUrl = URL.createObjectURL(blob);
  let image: HTMLImageElement | undefined;
  try {
    image = await loadImage(ownedUrl, signal);
    signal?.throwIfAborted();
    await retainFolderThumbnail(asset, image, geometry, expectedGeneration, blob, url);
  } finally {
    if (!image || getFolderThumbnail(asset)?.image !== image) {
      if (image) image.src = "";
      URL.revokeObjectURL(ownedUrl);
    }
  }
}

/** Join only a live transfer. A waiting native request can still be promoted. */
export function joinFolderThumbnailLoad(asset: AssetSummary, signal?: AbortSignal): Promise<void> | undefined {
  const source = pending.get(asset.path);
  if (!source?.load || source.load.controller.signal.aborted || source.key !== folderThumbnailKey(asset)) return;
  return subscribeLoad(source, source.load, signal);
}

export async function preloadFolderThumbnail(
  asset: AssetSummary, url: string, geometry?: PreviewGeometry, signal?: AbortSignal,
): Promise<void> {
  return startFolderThumbnailLoad(asset, url, geometry, signal)?.consumer;
}

/** The queue and native lease follow the physical transfer, even if the
 * initiating consumer leaves while another subscriber is still reading.
 */
export function startFolderThumbnailLoad(
  asset: AssetSummary, url: string, geometry?: PreviewGeometry, signal?: AbortSignal,
): { consumer: Promise<void>; transfer: Promise<void> } | undefined {
  signal?.throwIfAborted();
  if (getFolderThumbnail(asset)) return;
  const key = folderThumbnailKey(asset);
  const source = claim(asset.path, key);
  let load = source.load;
  if (!load || load.controller.signal.aborted) {
    const controller = new AbortController();
    const created: PendingLoad = { controller, consumers: 0, promise: Promise.resolve() };
    created.promise = loadFolderThumbnail(asset, url, geometry, controller.signal, generation)
      .finally(() => {
        if (source.load === created) source.load = undefined;
        forgetIdle(asset.path, source);
      });
    load = created;
    source.load = created;
  }
  return { consumer: subscribeLoad(source, load, signal), transfer: load.promise };
}

async function subscribeLoad(source: PendingSource, shared: PendingLoad, signal?: AbortSignal) {
  shared.consumers += 1;
  let abort: (() => void) | undefined;
  try {
    await new Promise<void>((resolve, reject) => {
      abort = () => reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
      signal?.addEventListener("abort", abort, { once: true });
      shared.promise.then(resolve, reject);
      if (signal?.aborted) abort();
    });
  } finally {
    if (abort) signal?.removeEventListener("abort", abort);
    shared.consumers -= 1;
    if (!shared.consumers && source.load === shared) shared.controller.abort();
  }
}
