import { retainMediaResource } from "./mediaResourceLease";
import { clearFolderThumbnails } from "./folderThumbnailCache";

interface BrowserImageSize {
  width: number;
  height: number;
}

interface BrowserImageResource extends BrowserImageSize {
  decodedBytes: number;
  /**
   * Keep the decoded browser resource alive after its virtualized DOM node is
   * unmounted. Without this reference, WebView is free to discard the image
   * and the next mount can hit the Tauri asset protocol again.
   */
  image?: HTMLImageElement | HTMLCanvasElement;
  release?: () => void;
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
let activeResourceScope: string | undefined;
let retainedDecodedBytes = 0;
let protectedUrls = new Set<string>();
// Only speculative loads are cancellable here. Mounted images own their own
// DOM nodes and leases even when they use the same URL.
const preloads = new Set<{ url: string; invalidate: () => void }>();

/** Logical RGBA size charged to the general cache. No per-entry walk on input. */
export function getBrowserImageStats() {
  return { count: readyImages.size, decodedBytes: retainedDecodedBytes };
}

/** Prefer selected and nearby resources, while always respecting the hard budget. */
export function protectBrowserImages(urls: readonly string[]): void {
  protectedUrls = new Set(urls);
}

export function touchBrowserImage(url: string): void {
  const resource = readyImages.get(url);
  if (!resource) return;
  readyImages.delete(url);
  readyImages.set(url, resource);
}

function estimateDecodedBytes(size: BrowserImageSize): number {
  const width = Number.isFinite(size.width) ? Math.max(0, Math.floor(size.width)) : 0;
  const height = Number.isFinite(size.height) ? Math.max(0, Math.floor(size.height)) : 0;
  return width * height * 4;
}

function evictOldestResourcesUntilWithinBudget(): void {
  while (
    readyImages.size > BROWSER_IMAGE_RESOURCE_LIMITS.maxEntries
    || retainedDecodedBytes > BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes
  ) {
    const oldestUrl = [...readyImages.keys()].find((url) => !protectedUrls.has(url))
      ?? readyImages.keys().next().value;
    if (!oldestUrl) return;
    const oldest = readyImages.get(oldestUrl);
    oldest?.release?.();
    readyImages.delete(oldestUrl);
    retainedDecodedBytes -= oldest?.decodedBytes ?? 0;
  }
  const leased = [...readyImages.entries()].filter(([, resource]) => resource.release);
  let excess = leased.length - BROWSER_IMAGE_RESOURCE_LIMITS.maxResourceLeases;
  for (const [, resource] of [
    ...leased.filter(([url]) => !protectedUrls.has(url)),
    ...leased.filter(([url]) => protectedUrls.has(url)),
  ]) {
    if (excess <= 0) break;
    // Retain decoded pixels; relinquish only the native artifact pin. A
    // mounted consumer owns its own lease and can recover an expired URL.
    resource.release?.();
    resource.release = undefined;
    excess -= 1;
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
  return readyImages.get(url);
}

export function markBrowserImageReady(
  url: string,
  size: BrowserImageSize,
  image?: HTMLImageElement | HTMLCanvasElement,
  resourceId?: string,
): void {
  const current = readyImages.get(url);
  const decodedBytes = estimateDecodedBytes(size);
  if (current?.resourceId !== resourceId) current?.release?.();
  retainedDecodedBytes += decodedBytes - (current?.decodedBytes ?? 0);
  readyImages.delete(url);
  readyImages.set(url, {
    ...size,
    decodedBytes,
    image: image ?? current?.image,
    resourceId,
    release: (current?.resourceId === resourceId ? current?.release : undefined)
      ?? (resourceId ? retainMediaResource(resourceId) : undefined),
  });
  evictOldestResourcesUntilWithinBudget();
}

/** Discards all retained resources in response to an explicit app update. */
export function clearBrowserImageResources(): void {
  for (const preload of preloads) preload.invalidate();
  clearFolderThumbnails();
  for (const resource of readyImages.values()) resource.release?.();
  readyImages.clear();
  protectedUrls.clear();
  retainedDecodedBytes = 0;
}

/** Keeps resources across virtual mounts, but not across asset browsers. */
export function setBrowserImageResourceScope(scope: string): void {
  if (activeResourceScope !== undefined && activeResourceScope !== scope) {
    clearBrowserImageResources();
  }
  activeResourceScope = scope;
}

export function discardBrowserImageResource(url: string | undefined): void {
  if (!url) return;
  for (const preload of preloads) if (preload.url === url) preload.invalidate();
  const resource = readyImages.get(url);
  if (!resource) return;
  resource.release?.();
  readyImages.delete(url);
  retainedDecodedBytes -= resource.decodedBytes;
}

// Only speculative Full uses this gate. A mounted consumer always has priority.
// The filmstrip bounds the protected set, so this never scans the entire cache.
function canPreload(size: BrowserImageSize): boolean {
  let available = BROWSER_IMAGE_RESOURCE_LIMITS.maxDecodedBytes;
  for (const url of protectedUrls) available -= readyImages.get(url)?.decodedBytes ?? 0;
  return estimateDecodedBytes(size) <= available;
}

/** Loads and decodes an image so a later loupe switch can paint it immediately. */
export function preloadBrowserImage(
  url: string, signal?: AbortSignal, resourceId?: string, size?: BrowserImageSize,
): Promise<void> {
  if (readyImages.has(url)) {
    touchBrowserImage(url);
    return Promise.resolve();
  }

  if (size && !canPreload(size)) return Promise.resolve();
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
    const preload = { url, invalidate: () => fail(new Error("Image preload was invalidated")) };
    preloads.add(preload);
    image.onload = () => {
      const actual = { width: image.naturalWidth, height: image.naturalHeight };
      if (readyImages.has(url) || !canPreload(actual)) {
        cleanup();
        resolve();
        return;
      }
      void image.decode().then(() => {
        if (!preloads.has(preload)) return;
        // The selected photo may have completed while this image decoded.
        if (!readyImages.has(url) && canPreload(actual)) {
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
