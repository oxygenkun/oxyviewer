import { mediaResourceOwners, releaseUnretainedMediaResource, type MediaResourceOwners } from "@/lib/cache/mediaResourceLease";
import { useCallback, useSyncExternalStore } from "react";
import type { ImageProjection, PreviewResult, RenderLevel } from "@/types";
import type { PreviewResult as NativePreviewResult } from "@/generated/contracts";
import {
  clearBrowserImageResources,
  discardBrowserImageResource,
  hasLeasedBrowserImage,
  touchBrowserImage,
} from "@/lib/cache/browserImageCache";
import { mediaProtocolUrl } from "@/lib/media/mediaProtocolUrl";
import { sharedThumbnailRequests } from "@/lib/preview/sharedThumbnailRequests";
import { discardFolderThumbnail } from "@/lib/cache/folderThumbnailCache";

export interface ImageProjectionMirror extends Omit<ImageProjection, "result"> {
  result?: PreviewResult;
}

export type FullSource = Pick<ImageProjection, "sourceRevision" | "validAt">;

// Persistence can advance stateRevision without changing the accepted image.
export function sameFullSource(left: FullSource, right: FullSource) {
  return left.sourceRevision === right.sourceRevision && left.validAt === right.validAt;
}

// A directory can retain many thousands of projections. Only publish the
// changed path. React snapshots are the immutable individual level records.
type Levels = Partial<Record<RenderLevel, ImageProjectionMirror>>;
const records = new Map<string, Levels>();
// The last owner can leave after a successful preload, e.g. on pixel eviction.
// A later mount's retain must not turn that old lease back into a live one.
const preloadOwners = new WeakMap<ImageProjectionMirror, { group: MediaResourceOwners; sourceKey?: string }>();
// Only speculative requests participate in releasedFullPreload. Losing
// selected pixels must not change when a subsequent selection can start.
const selectedSources = new WeakMap<ImageProjectionMirror, { sourceKey: string; group?: MediaResourceOwners }>();
const renewedGroups = new WeakSet<MediaResourceOwners>();

// The event may precede the command response. A late response with the same
// resource ID can pass acceptance even after the projection has changed.
export function noteSelectedFullResponse(response: ImageProjection, sourceKey: string) {
  const current = getImageProjection(response.path, "full");
  if (current?.status === "ready" && response.status === "ready" && response.level === "full"
    && current.stateRevision === response.stateRevision && sameFullSource(current, response) && response.result?.resource
    && current.result?.resource?.resourceId === response.result.resource.resourceId
    && current.result.satisfaction !== "interim" && selectedSources.get(current)?.sourceKey !== sourceKey) {
    selectedSources.set(current, { sourceKey });
  }
}

export function noteSelectedFullDecode(record: ImageProjectionMirror, sourceKey: string) {
  const selected = selectedSources.get(record);
  const result = record.result;
  if (selected?.sourceKey !== sourceKey || getImageProjection(record.path, "full") !== record
    || !result?.resource || !hasLeasedBrowserImage(result.url, result.resource.resourceId)) return;
  selected.group = mediaResourceOwners(result.resource.resourceId);
}

// A selected image can finish decoding before or after its lease renewal.
export function noteFullRenewal(id: string, live: boolean) {
  const group = mediaResourceOwners(id);
  if (!group) return;
  if (live) renewedGroups.add(group);
  else renewedGroups.delete(group);
}

export function noteFullPreload(path: string, id: string, sourceKey?: string) {
  const current = getImageProjection(path, "full");
  if (current?.result?.resource?.resourceId !== id) return;
  const group = mediaResourceOwners(id);
  if (!group) return;
  const url = current.result.url;
  const retained = sourceKey && url && hasLeasedBrowserImage(url, id);
  // A new owner can replace the released group only after this preload
  // renewed the resource and retained the current pixels.
  const previous = preloadOwners.get(current);
  if (previous && previous.group !== group && !retained) return;
  if (retained) renewedGroups.add(group);
  preloadOwners.set(current, { group, sourceKey: retained ? sourceKey : undefined });
}

export function releasedFullPreload(record?: ImageProjectionMirror) {
  return record && preloadOwners.get(record)?.group.count === 0 ? record.result?.resource?.resourceId : undefined;
}

/** Only a speculative repeat may skip admission. Selection still validates
 * the native source even if these pixels are immediately drawable. */
export function reuseFullPreload(path: string, sourceKey: string): boolean {
  const current = getImageProjection(path, "full");
  if (current?.status !== "ready") return false;
  const result = current.result;
  const preload = preloadOwners.get(current);
  const selected = selectedSources.get(current);
  const group = preload?.sourceKey === sourceKey && preload.group.count ? preload.group
    : selected?.sourceKey === sourceKey ? selected.group : undefined;
  if (!group?.count || !renewedGroups.has(group)
    || result?.renderLevel !== "full" || result.satisfaction === "interim"
    || !result.url || !result.resource || !hasLeasedBrowserImage(result.url, result.resource.resourceId)) return false;
  touchBrowserImage(result.url);
  return true;
}

const listeners = new Map<string, Set<() => void>>();
const resetListeners = new Set<() => void>();
let generation = 0;

export function getImageProjection(path: string, level: RenderLevel) {
  return records.get(path)?.[level];
}

export function subscribeImagePath(path: string, listener: () => void) {
  let group = listeners.get(path);
  if (!group) {
    group = new Set();
    listeners.set(path, group);
  }
  group.add(listener);
  return () => {
    group.delete(listener);
    if (!group.size && listeners.get(path) === group) listeners.delete(path);
  };
}

export function useImageProjection(path: string, level: RenderLevel | undefined) {
  const subscribe = useCallback((listener: () => void) =>
    level ? subscribeImagePath(path, listener) : () => {}, [path, level]);
  return useSyncExternalStore(subscribe, () => level ? getImageProjection(path, level) : undefined);
}

function subscribeReset(listener: () => void) {
  resetListeners.add(listener);
  return () => { resetListeners.delete(listener); };
}

export function useImageProjectionGeneration() {
  return useSyncExternalStore(subscribeReset, () => generation);
}

function notifyReset() {
  generation++;
  resetListeners.forEach(listener => listener());
  listeners.forEach(group => group.forEach(listener => listener()));
}

const imageProjectionKey = (path: string, level: RenderLevel) => `${path}\0${level}`;
const retiredSources = new Map<string, string>();

/** Read-only frontend mirror of image artifacts accepted by Rust. */
function projectionResultUrl(result: NativePreviewResult): string {
  if (result.resource) return mediaProtocolUrl(result.resource.url);
  const nativeWindow = window as Window & { __TAURI_INTERNALS__?: unknown };
  return nativeWindow.__TAURI_INTERNALS__ ? "" : result.path;
}

export function acceptImageProjection(projection: ImageProjection) {
  const retiredKey = imageProjectionKey(projection.path, projection.level);
  if (retiredSources.get(retiredKey) === projection.sourceRevision) {
    const id = projection.result?.resource?.resourceId;
    if (id) releaseUnretainedMediaResource(id);
    return false;
  }
  const { path, level } = projection;
  const current = getImageProjection(path, level);
  if (current && current.stateRevision >= projection.stateRevision) {
    const id = projection.result?.resource?.resourceId;
    if (id && id !== current.result?.resource?.resourceId) releaseUnretainedMediaResource(id);
    return id !== undefined && id === current.result?.resource?.resourceId;
  }
  const result = projection.result
    ? {
        ...projection.result,
        url: projectionResultUrl(projection.result),
        geometry: projection.result.geometry ?? undefined,
      }
    : current?.sourceRevision === projection.sourceRevision ? current.result : undefined;
  const levels = records.get(path) ?? {};
  levels[level] = { ...projection, result };
  if (level === "full" && current && result?.resource && current.result?.resource?.resourceId === result.resource.resourceId) {
    const sameSource = sameFullSource(current, projection);
    const preload = preloadOwners.get(current);
    if (preload) {
      preloadOwners.set(levels[level], sameSource ? preload : { group: preload.group });
    }
    const selected = selectedSources.get(current);
    if (sameSource && selected?.group?.count) selectedSources.set(levels[level], selected);
  }
  records.set(path, levels);
  if (current) {
    const id = current.result?.resource?.resourceId;
    if (id && (projection.result || current.sourceRevision !== projection.sourceRevision)
      && id !== projection.result?.resource?.resourceId) releaseUnretainedMediaResource(id);
    // Registered resources have immutable URLs. Persistence/status updates for
    // the same resource must not discard already decoded pixels.
    const sourceChanged = current.sourceRevision !== projection.sourceRevision;
    const unregistered = projection.result && !projection.result.resource;
    if (sourceChanged || unregistered) {
      discardBrowserImageResource(current.result?.url);
      discardBrowserImageResource(result?.url);
      // While native Full is being restored, Loading may carry metadata
      // without a usable URL. Only a changed source or a replacement
      // mutable browser URL invalidates the independent folder copy.
      if (sourceChanged || result?.url) discardFolderThumbnail(path);
    }
  }
  listeners.get(path)?.forEach(listener => listener());
  return true;
}

export function invalidateImageDirectory(directory: string) {
  sharedThumbnailRequests.invalidate(directory);
  clearBrowserImageResources();
  const normalized = directory.replace(/[\\/]+$/, "").toLocaleLowerCase();
  for (const path of records.keys()) {
    if (path.replace(/[\\/][^\\/]+$/, "").toLocaleLowerCase() === normalized) records.delete(path);
  }
  notifyReset();
}

/** Releases only one removed asset while preserving the current folder's decoded thumbnails. */
export function invalidateImageAsset(path: string) {
  sharedThumbnailRequests.invalidatePath(path);
  const levels = records.get(path);
  if (levels) {
    records.delete(path);
    for (const projection of Object.values(levels)) {
      const id = projection.result?.resource?.resourceId;
      if (id) releaseUnretainedMediaResource(id);
      discardBrowserImageResource(projection.result?.url);
      retiredSources.delete(imageProjectionKey(path, projection.level));
    }
  }
  discardFolderThumbnail(path);
  if (levels) listeners.get(path)?.forEach(listener => listener());
}

export function clearImageProjections() {
  retiredSources.clear();
  sharedThumbnailRequests.invalidate();
  clearBrowserImageResources();
  records.clear();
  notifyReset();
}

/** Regeneration retains other levels and the currently displayed resource lease. */
export function invalidateImageProjection(path: string, level: RenderLevel) {
  const levels = records.get(path);
  const projection = levels?.[level];
  if (!levels || !projection) return;
  const id = projection.result?.resource?.resourceId;
  if (id) releaseUnretainedMediaResource(id);
  const key = imageProjectionKey(path, level);
  retiredSources.delete(key);
  retiredSources.set(key, projection.sourceRevision);
  if (retiredSources.size > 256) retiredSources.delete(retiredSources.keys().next().value!);
  delete levels[level];
  if (!Object.keys(levels).length) records.delete(path);
  listeners.get(path)?.forEach(listener => listener());
}
