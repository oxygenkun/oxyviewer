import { retainMediaResource } from "./mediaResourceLease";
import { clearFolderThumbnails, drainRetiredUrls } from "./folderThumbnailCache";

interface BrowserImageSize {
  width: number;
  height: number;
}

interface BrowserImageResource {
  size: BrowserImageSize;
  decodedBytes: number;
  /**
   * Keep the decoded browser resource alive after its virtualized DOM node is
   * unmounted. Without this reference, WebView is free to discard the image
   * and the next mount can hit the Tauri asset protocol again.
   */
  image?: HTMLImageElement | HTMLCanvasElement;
  resourceId?: string;
}

export const BROWSER_IMAGE_RESOURCE_LIMITS = Object.freeze({
  maxEntries: 1_024,
  maxDecodedBytes: 512 * 1024 * 1024,
  // The native registry has 512 slots. Keep capacity for newly visible work
  // even when thousands of tiny decoded thumbnails fit in the pixel budget.
  maxResourceLeases: 256,
});

// The owner of this cache is the WebView session, not an individual virtual
// row. The Map's insertion order tracks least-recently-used resources.
const readyImages = new Map<string, BrowserImageResource>();
// Native pins have a smaller cap than decoded pixels. Keep their release
// callbacks in the same LRU order without scanning every drawable on insert.
const leases = new Map<string, () => void>();
let activeResourceScope: string | undefined;
let retainedDecodedBytes = 0;
let protectedUrls = new Set<string>();
// Only speculative loads are cancellable here. Mounted images own their own
// DOM nodes and leases even when they use the same URL.
const preloads = new Set<{ url: string; signal?: AbortSignal; invalidate: () => void }>();

/** Logical RGBA size charged to the general cache. No per-entry walk on input. */
export function getBrowserImageStats() {
  return { count: readyImages.size, decodedBytes: retainedDecodedBytes };
}

/** Prefer selected and nearby resources, while always respecting the hard budget. */
export function protectBrowserImages(urls: readonly string[]): void {
  protectedUrls = new Set(urls);
}

function setNewest<T>(entries: Map<string, T>, url: string, value: T) {
  entries.delete(url);
  entries.set(url, value);
}

export function touchBrowserImage(url: string): void {
  const resource = readyImages.get(url);
  if (!resource) return;
  setNewest(readyImages, url, resource);
  const release = leases.get(url);
  if (release) setNewest(leases, url, release);
}

function releaseLease(url: string) {
  const release = leases.get(url);
  if (!release) return;
  leases.delete(url);
  release();
}

function evictImage(url: string) {
  const resource = readyImages.get(url);
  if (!resource) return;
  readyImages.delete(url);
  retainedDecodedBytes -= resource.decodedBytes;
  releaseLease(url);
}

// Called only when over a hard limit. If all entries are protected,
// the least recently used entry still has to go.
function oldestCandidate(entries: Map<string, unknown>): string {
  for (const url of entries.keys()) {
    if (!protectedUrls.has(url)) return url;
  }
  return entries.keys().next().value!;
}

function estimateDecodedBytes(size: BrowserImageSize): number {
  const width = Number.isFinite(size.width) ? Math.max(0, Math.floor(size.width)) : 0;
  const height = Number.isFinite(size.height) ? Math.max(0, Math.floor(size.height)) : 0;
  return width * height * 4;
}

function evictOldestResourcesUntilWithinBudget(): void {
  if (retainedDecodedBytes > BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes) drainRetiredUrls();
  while (
    readyImages.size > BROWSER_IMAGE_RESOURCE_LIMITS.maxEntries
    || retainedDecodedBytes > BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes
  ) {
    evictImage(oldestCandidate(readyImages));
  }
  while (leases.size > BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases) {
    // The pixels stay available. Mounted consumers own independent leases.
    releaseLease(oldestCandidate(leases));
  }
}

/** Highest-quality decoded candidate wins without starting another decode. */
export function firstReadyBrowserImage(urls: readonly (string | undefined)[]): string | undefined {
  return urls.find((url): url is string => Boolean(url && readyImages.has(url)));
}

export function getBrowserImageDrawable(url: string): HTMLImageElement | HTMLCanvasElement | undefined {
  const resource = readyImages.get(url);
  if (resource) touchBrowserImage(url);
  return resource?.image;
}

export function getBrowserImageResourceId(url: string): string | undefined {
  return readyImages.get(url)?.resourceId;
}

/** Another reader can keep the resource alive after the cache loses its
 * own lease. A speculative repeat needs both the pixels and that lease. */
export function hasLeasedBrowserImage(url: string, resourceId: string): boolean {
  const entry = readyImages.get(url);
  return !!entry?.image && entry.resourceId === resourceId && leases.has(url);
}

export function isBrowserImageReady(url: string): boolean {
  return readyImages.has(url);
}

export function browserImageSourceWhenEnabled(
  url: string | undefined,
  enabled: boolean,
): string | undefined {
  return url && (enabled || readyImages.has(url)) ? url : undefined;
}

export function getBrowserImageSize(url: string): BrowserImageSize | undefined {
  return readyImages.get(url)?.size;
}

export function markBrowserImageReady(
  url: string,
  size: BrowserImageSize,
  image?: HTMLImageElement | HTMLCanvasElement,
  resourceId?: string,
): void {
  const decodedBytes = estimateDecodedBytes(size);
  // Mounted consumers keep their own pixels and leases. No amount of LRU
  // eviction can fit this image, but its previous entry is now stale.
  if (decodedBytes > BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes) {
    drainRetiredUrls();
    evictImage(url);
    return;
  }
  const current = readyImages.get(url);
  if (current?.resourceId !== resourceId) releaseLease(url);
  if (resourceId) setNewest(leases, url, leases.get(url) ?? retainMediaResource(resourceId));
  retainedDecodedBytes += decodedBytes - (current?.decodedBytes ?? 0);
  setNewest(readyImages, url, {
    // React retains this size after eviction. Keep pixel owners out of it.
    size: { width: size.width, height: size.height },
    decodedBytes,
    image: image ?? current?.image,
    resourceId,
  });
  evictOldestResourcesUntilWithinBudget();
}

/** Discards all retained resources in response to an explicit app update. */
export function clearBrowserImageResources(reason: "switch" | "clear" = "clear"): void {
  for (const preload of preloads) preload.invalidate();
  clearFolderThumbnails(reason);
  for (const release of leases.values()) release();
  leases.clear();
  readyImages.clear();
  protectedUrls.clear();
  retainedDecodedBytes = 0;
}

/** Keeps resources across virtual mounts, but not across asset browsers. */
export function setBrowserImageResourceScope(scope: string): void {
  if (activeResourceScope !== undefined && activeResourceScope !== scope) {
    clearBrowserImageResources("switch");
  }
  activeResourceScope = scope;
}

export function discardBrowserImageResource(url: string | undefined): void {
  if (!url) return;
  for (const preload of preloads) if (preload.url === url) preload.invalidate();
  evictImage(url);
}

// Only speculative Full uses this gate. A mounted consumer always has priority.
// The filmstrip bounds the protected set, so this never scans the entire cache.
// Even an unknown rendition needs at least one pixel. Recheck its actual
// dimensions before retaining it.
export function canPreloadBrowserImage(size?: BrowserImageSize): boolean {
  let available = BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes;
  for (const url of protectedUrls) available -= readyImages.get(url)?.decodedBytes ?? 0;
  return (size ? estimateDecodedBytes(size) : 4) <= available;
}

/** The speculative slot can outlive a selection only during browser delivery
 * of the same registered URL. Invalidation removes it synchronously. */
export function isBrowserImagePreloading(url: string, signal: AbortSignal) {
  for (const preload of preloads) {
    if (preload.signal === signal && preload.url === url) return true;
  }
  return false;
}

/** Loads and decodes an image so a later loupe switch can paint it immediately. */
export function preloadBrowserImage(
  url: string, signal?: AbortSignal, resourceId?: string, size?: BrowserImageSize,
): Promise<void> {
  if (readyImages.has(url)) {
    touchBrowserImage(url);
    return Promise.resolve();
  }

  if (!canPreloadBrowserImage(size)) return Promise.resolve();
  return new Promise((resolve, reject) => {
    if (signal?.aborted) {
      reject(signal.reason ?? new DOMException("Aborted", "AbortError"));
      return;
    }
    const image = new Image();
    image.crossOrigin = "anonymous";
    const cleanup = () => {
      preloads.delete(preload);
      image.onload = null;
      image.onerror = null;
      signal?.removeEventListener("abort", abort);
    };
    const fail = (error: unknown) => {
      if (!preloads.has(preload)) return;
      cleanup();
      image.src = "";
      reject(error);
    };
    const abort = () => fail(signal?.reason ?? new DOMException("Aborted", "AbortError"));
    const preload = { url, signal, invalidate: () => fail(new Error("Image preload was invalidated")) };
    preloads.add(preload);
    image.onload = () => {
      const actual = { width: image.naturalWidth, height: image.naturalHeight };
      if (readyImages.has(url) || !canPreloadBrowserImage(actual)) {
        cleanup();
        resolve();
        return;
      }
      void image.decode().then(() => {
        if (!preloads.has(preload)) return;
        // The selected photo may have completed while this image decoded.
        if (!readyImages.has(url) && canPreloadBrowserImage(actual)) {
          markBrowserImageReady(url, actual, image, resourceId);
        }
        cleanup();
        resolve();
      }, fail);
    };
    image.onerror = () => fail(new Error(`failed to preload ${url}`));
    signal?.addEventListener("abort", abort, { once: true });
    image.src = url;
  });
}
