import { listen } from "@tauri-apps/api/event";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import { flushSync } from "react-dom";
import {
  cancelHeifDecode,
  heifTileUrl,
  isTauri,
  renewMediaResource,
  startHeifFull,
} from "@/lib/api";
import {
  canPreloadBrowserImage, getBrowserImageDrawable, getBrowserImageResourceId, markBrowserImageReady,
} from "@/lib/cache/browserImageCache";
import { retainMediaResource, releaseUnretainedMediaResource } from "@/lib/cache/mediaResourceLease";
import { getFolderThumbnail } from "@/lib/cache/folderThumbnailCache";
import { heifDisplayKey } from "@/lib/preview/preview";
import { expectedHeifTiles, HeifTileProgressTracker } from "@/lib/preview/heifTileProgress";
import { perfMark, isPerfActive } from "@/lib/diagnostics/perfProbe";
import { trackLoupeTiles } from "@/lib/diagnostics/loupeTileCoverage";
import { beginPreviewDebug } from "@/lib/diagnostics/previewDebug";
import type {
  AssetSummary,
  HeifBaseReady,
  HeifDecodeStatus,
  HeifDiagnostics,
  HeifStatusEvent,
  HeifTileReady,
  PreviewResult,
  PreviewPriority,
} from "@/types";

let nextGeneration = 0;

type DisplaySize = HeifBaseReady["displaySize"];

function fitsPreload(asset: AssetSummary, size?: DisplaySize, generation?: number) {
  // A retained thumbnail may already describe the upright Full extent.
  // Never estimate it from the thumbnail raster or wait for metadata.
  size ??= getFolderThumbnail(asset)?.geometry?.displaySize;
  if (canPreloadBrowserImage(size ?? { width: 1, height: 1 })) return true;
  perfMark("heif:preload-budget", { assetName: asset.name, generation, width: size?.width, height: size?.height });
  return false;
}

function fitsCanvas(size: DisplaySize, reference?: DisplaySize) {
  return !reference || (size.width === reference.width && size.height === reference.height);
}

function measuredBounds(canvas: HTMLCanvasElement | null) {
  if (!isPerfActive() || !canvas) return undefined;
  const { x, y, width, height } = canvas.getBoundingClientRect();
  return { x, y, width, height };
}

interface HeifTileCanvasProps {
  asset: AssetSummary;
  displaySharpening: boolean;
  onArtifactDisplayed?: () => void;
  onPresentationReady?: () => void;
  priority?: PreviewPriority;
  onImageSize: (size: DisplaySize) => void;
  previewDisplaySize?: DisplaySize;
  onStatus: (status: HeifDecodeStatus, diagnostics?: HeifDiagnostics) => void;
}

export function HeifTileCanvas({
  asset,
  displaySharpening,
  onArtifactDisplayed,
  onPresentationReady,
  priority = "loupe",
  onImageSize,
  previewDisplaySize,
  onStatus,
}: HeifTileCanvasProps) {
  const canvasRef = useRef<HTMLCanvasElement>(null);
  const baseHost = useRef<HTMLDivElement>(null);
  const previewSizeRef = useRef(previewDisplaySize);
  // A complete canvas or a matching native base covers the whole frame.
  // Only exposed partial tiles depend on a thumbnail that may arrive later.
  const [layer, setLayer] = useState<"hidden" | "partial" | "covered">("hidden");
  const endBase = useRef<(() => void) | undefined>(undefined);
  const memoryHostRef = useRef<HTMLDivElement>(null);
  const memoryKey = heifDisplayKey(asset, displaySharpening);
  const restored = useRef(false);
  const [retainedPresentation, setRetainedPresentation] = useState<{ identity: string; resourceId?: string }>();
  useLayoutEffect(() => {
    restored.current = false;
    // A speculative hit must not reparent a canvas mounted by the viewer.
    if (priority === "preload") return;
    const image = getBrowserImageDrawable(memoryKey);
    const host = memoryHostRef.current;
    if (!image || !host) return;
    const width = image instanceof HTMLImageElement ? image.naturalWidth : image.width;
    const height = image instanceof HTMLImageElement ? image.naturalHeight : image.height;
    // Reattach the retained presentation itself. Drawing a 33 MP image into
    // a fresh canvas on every return costs hundreds of milliseconds in WebKit.
    image.className = "loupe__heif-canvas";
    // A finished preload can unmount while its node still has the pending
    // style. Only completed drawables enter this cache.
    image.style.visibility = "visible";
    host.appendChild(image);
    restored.current = true;
    const resourceId = getBrowserImageResourceId(memoryKey);
    setRetainedPresentation((current) => current?.identity === memoryKey && current.resourceId === resourceId
      ? current : { identity: memoryKey, resourceId });
    perfMark("image:loaded", {
      assetName: asset.name, large: true, stage: "full", renderLevel: "full", width, height,
    });
    perfMark("heif:memory-cache-hit", { assetName: asset.name, width, height });
    onImageSize({ width, height });
    onStatus("complete");
    onArtifactDisplayed?.();
    onPresentationReady?.();
    return () => { if (image.parentElement === host) image.remove(); };
  }, [asset.name, memoryKey, priority, onImageSize, onStatus, onArtifactDisplayed, onPresentationReady]);
  const [cachedImage, setCachedImage] = useState<{
    identity: string;
    generation: number;
    result: PreviewResult;
  }>();
  const [displayedCachedImage, setDisplayedCachedImage] = useState<typeof cachedImage>();
  const visibleCachedImage = displayedCachedImage?.identity === memoryKey
    ? displayedCachedImage.result : undefined;
  const preview = visibleCachedImage ?? previewDisplaySize;
  useLayoutEffect(() => {
    previewSizeRef.current = preview;
    const canvas = canvasRef.current;
    if (layer === "partial" && canvas && preview && !fitsCanvas(canvas, preview)) {
      setLayer("hidden");
      onImageSize({ width: preview.width, height: preview.height });
    }
  }, [preview, layer, onImageSize]);
  const candidateCachedImage = cachedImage?.identity === memoryKey ? cachedImage.result : undefined;
  const pendingCachedImage = candidateCachedImage?.url !== visibleCachedImage?.url
    ? candidateCachedImage : undefined;
  const replacementId = visibleCachedImage && pendingCachedImage?.resource?.resourceId;
  const [recovery, setRecovery] = useState(0);
  const resourceIdentity = [...new Set([
    ...[visibleCachedImage, pendingCachedImage].map((result) => result?.resource?.resourceId),
    retainedPresentation?.identity === memoryKey ? retainedPresentation.resourceId : undefined,
  ].filter(Boolean))].sort().join("\u0000");
  useLayoutEffect(() => {
    const ids = resourceIdentity ? resourceIdentity.split("\u0000") : [];
    if (!ids.length) return;
    const releases = ids.map(retainMediaResource);
    let disposed = false;
    let recovering = false;
    const renew = () => {
      if (recovering) return;
      void Promise.all(ids.map((id) => renewMediaResource(id).catch(() => false))).then((live) => {
        if (live.every(Boolean) || disposed || recovering) return;
        // Keep the old pixels mounted, but don't restart a healthy replacement
        // because the displayed descriptor is still expired.
        if (replacementId && live[ids.indexOf(replacementId)]) return;
        recovering = true;
        setRecovery((value) => value + 1);
      });
    };
    renew();
    const timer = window.setInterval(renew, 10_000);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      releases.forEach((release) => release());
    };
  }, [resourceIdentity, replacementId]);

  useEffect(() => {
    if (!isTauri() || restored.current) return;
    setLayer("hidden");
    const generation = ++nextGeneration;
    const debug = __OXY_DEBUG__
      ? beginPreviewDebug({
          assetName: asset.name,
          stage: "heif-full-session",
          priority,
        })
      : undefined;
    if (__OXY_DEBUG__) debug?.start();
    // Progress tracking also runs when the E2E performance harness is active,
    // so release builds still observe tile milestones (docs/PERF_E2E.md).
    const perf = isPerfActive();
    const track = __OXY_DEBUG__ || perf;
    const mark = perf ? (name: string, detail?: Record<string, unknown>) =>
      perfMark(name, { assetName: asset.name, generation, ...detail }) : undefined;
    let requested = false;
    let sessionId: string | undefined;
    let disposed = false;
    const tileRequests = new AbortController();
    const baseRequests = new AbortController();
    const host = baseHost.current;
    let baseEdge = 0;
    let baseSize: DisplaySize | undefined;
    let sessionSize: DisplaySize | undefined;
    const clearBase = () => {
      baseRequests.abort();
      host?.replaceChildren();
    };
    endBase.current = clearBase;
    const receiveBase = async ({ resource, width, height, displaySize }: HeifBaseReady) => {
      const edge = Math.max(width, height);
      const stale = () => disposed || baseRequests.signal.aborted || edge <= baseEdge
        || !fitsCanvas(displaySize, baseSize ?? previewSizeRef.current)
        || !fitsCanvas(displaySize, sessionSize);
      try {
        if (!host || stale()) return;
        const response = await fetch(heifTileUrl(resource.url), { signal: baseRequests.signal });
        if (!response.ok || stale()) return;
        const buffer = await response.arrayBuffer();
        if (stale() || buffer.byteLength !== width * height * 4) return;
        const canvas = document.createElement("canvas");
        canvas.width = width;
        canvas.height = height;
        canvas.className = "loupe__heif-canvas";
        const context = canvas.getContext("2d");
        if (!context) return;
        context.putImageData(new ImageData(new Uint8ClampedArray(buffer), width, height), 0, 0);
        // The first visible pixels and their logical extent must enter the
        // same paint. Later resolutions only replace pixels in that rectangle.
        if (!baseSize) {
          baseSize = displaySize;
          flushSync(() => {
            setLayer(current => current === "partial" ? "covered" : current);
            onImageSize(displaySize);
          });
          if (stale()) return;
        }
        host.replaceChildren(canvas);
        baseEdge = edge;
        mark?.("heif:base-painted", { width, height, bounds: measuredBounds(canvas) });
      } catch {
        // The existing grid image and independent full delivery stay usable.
      } finally {
        releaseUnretainedMediaResource(resource.resourceId);
      }
    };
    const unlisten: Array<() => void> = [];
    const stopListeners = () => {
      for (const stop of unlisten.splice(0)) stop();
    };
    const skipPreload = (size?: DisplaySize) => {
      if (priority !== "preload") return false;
      const hit = getBrowserImageDrawable(memoryKey);
      if (!hit && fitsPreload(asset, size, requested ? generation : undefined)) return false;
      stopListeners();
      tileRequests.abort();
      if (sessionId) {
        void cancelHeifDecode(sessionId);
        sessionId = undefined;
      }
      if (hit) {
        debug?.complete({ retained: true });
        onPresentationReady?.();
      } else {
        debug?.cancel();
        onStatus("cancelled");
      }
      return true;
    };
    const pendingTiles: HeifTileReady[] = [];
    const pendingStatuses: HeifStatusEvent[] = [];
    let progress: HeifTileProgressTracker | undefined;
    let recordDraw: ReturnType<typeof trackLoupeTiles> | undefined;
    let backendComplete = false;
    let presented = false;
    let backendDiagnostics: HeifDiagnostics | undefined;
    let firstTileFetched = false;
    let firstPaintFrame: number | undefined;
    let completionPaintFrame: number | undefined;
    let frontendFetchWorkMs = 0;
    let frontendDrawWorkMs = 0;
    let slowestTileMs = 0;
    const tileQueue: HeifTileReady[] = [];
    let activeTileFetches = 0;
    const maxConcurrentTileFetches = 4;

    const detail = track
      ? () => ({
          ...(progress?.snapshot() ?? {}),
          frontendFetchWorkMs: Number(frontendFetchWorkMs.toFixed(1)),
          frontendDrawWorkMs: Number(frontendDrawWorkMs.toFixed(1)),
          slowestTileMs: Number(slowestTileMs.toFixed(1)),
          bounds: measuredBounds(canvasRef.current),
          canvasVisibility: canvasRef.current ? getComputedStyle(canvasRef.current).visibility : undefined,
          backendDiagnostics,
        })
      : undefined;

    const maybeComplete = () => {
      if (
        tileRequests.signal.aborted
        || !backendComplete
        || !progress?.snapshot().allSettled
        || completionPaintFrame !== undefined
      ) return;
      completionPaintFrame = requestAnimationFrame(() => {
        completionPaintFrame = undefined;
        if (tileRequests.signal.aborted) return;
        const canvas = canvasRef.current;
        if (!canvas || !progress?.covers(canvas)) {
          tileRequests.abort();
          setLayer("hidden");
          onStatus("failed");
          mark?.("heif:incomplete-tiles", detail?.());
          debug?.fail(new Error("HEIF draws did not cover the full canvas"), detail?.());
          return;
        }
        if (skipPreload(canvas)) return;
        presented = true;
        // A conflicting geometry cannot be progressively composited over
        // the old preview. Commit that complete canvas and its size together.
        const clearArtifact = () => {
          setDisplayedCachedImage(undefined);
          setCachedImage(undefined);
        };
        if (priority === "preload") clearArtifact();
        else flushSync(() => {
          setLayer("covered");
          clearArtifact();
          onImageSize({ width: canvas.width, height: canvas.height });
        });
        if (disposed) return;
        markBrowserImageReady(memoryKey, { width: canvas.width, height: canvas.height }, canvas);
        clearBase();
        const completed = detail?.() ?? {};
        mark?.("heif:all-tiles-painted", completed);
        debug?.mark("all-tiles-painted", completed);
        debug?.complete(completed);
        onStatus("complete", backendDiagnostics);
        onPresentationReady?.();
      });
    };

    const drawTile = async (tile: HeifTileReady) => {
      const tileStarted = track ? performance.now() : 0;
      const fetchStarted = tileStarted;
      try {
        const response = await fetch(heifTileUrl(tile.url), { signal: tileRequests.signal });
        if (tileRequests.signal.aborted) return;
        if (!response.ok) throw new Error(`tile fetch returned ${response.status}`);
        const encoded = tile.payload === "jpeg";
        const payload = encoded
          ? await response.blob()
          : new Uint8ClampedArray(await response.arrayBuffer());
        if (tileRequests.signal.aborted) return;
        const fetchedAt = track ? performance.now() : 0;
        if (track) frontendFetchWorkMs += fetchedAt - fetchStarted;
        if (track && !firstTileFetched) {
          firstTileFetched = true;
          debug?.mark("first-tile-fetched", {
            x: tile.x,
            y: tile.y,
            bytes: payload instanceof Blob ? payload.size : payload.byteLength,
          });
        }
        const context = canvasRef.current?.getContext("2d");
        if (!context) throw new Error("HEIF canvas 2D context is unavailable");
        const drawStarted = track ? performance.now() : 0;
        if (payload instanceof Blob) {
          const bitmap = await createImageBitmap(payload);
          try {
            // The same canvas may now belong to a different selection. Decoding
            // is asynchronous even after the network response has completed.
            if (tileRequests.signal.aborted) return;
            context.drawImage(bitmap, tile.x, tile.y, tile.width, tile.height);
          } finally {
            bitmap.close();
          }
        } else {
          context.putImageData(
            new ImageData(payload, tile.width, tile.height),
            tile.x,
            tile.y,
          );
        }
        const drawnAt = track ? performance.now() : 0;
        if (track) {
          frontendDrawWorkMs += drawnAt - drawStarted;
          slowestTileMs = Math.max(slowestTileMs, drawnAt - tileStarted);
        }
        const settled = progress?.settle(tile, true);
        if (recordDraw && settled?.accepted) {
          recordDraw(tile, drawnAt);
          if (settled.firstDrawn) mark?.("heif:first-tile-drawn", { x: tile.x, y: tile.y });
        }
        if (settled?.firstDrawn && priority !== "preload") {
          const canvas = canvasRef.current;
          if (canvas && fitsCanvas(canvas, baseSize ?? previewSizeRef.current)) {
            // Canvas pixels are written outside React. Commit their visibility
            // and geometry before the next paint, even while other tiles decode.
            flushSync(() => {
              setLayer(baseSize ? "covered" : "partial");
              onImageSize({ width: canvas.width, height: canvas.height });
            });
          }
        }
        if (track && settled?.firstDrawn && firstPaintFrame === undefined) {
          firstPaintFrame = requestAnimationFrame(() => {
            firstPaintFrame = undefined;
            if (tileRequests.signal.aborted) return;
            mark?.("heif:first-tile-painted", detail?.());
            if (__OXY_DEBUG__) debug?.mark("first-tile-painted", detail?.());
          });
        }
        if (track && settled?.snapshot.allSettled) {
          debug?.mark("all-tiles-drawn", detail?.());
        }
      } catch (error) {
        if (!tileRequests.signal.aborted) {
          const settled = progress?.settle(tile, false);
          mark?.("heif:tile-error", { x: tile.x, y: tile.y });
          debug?.mark("tile-error", {
            x: tile.x,
            y: tile.y,
            error,
            progress: settled?.snapshot,
          });
        }
      } finally {
        activeTileFetches -= 1;
        pumpTileQueue();
        maybeComplete();
      }
    };

    const pumpTileQueue = () => {
      while (!tileRequests.signal.aborted && activeTileFetches < maxConcurrentTileFetches) {
        const tile = tileQueue.shift();
        if (!tile) return;
        activeTileFetches += 1;
        void drawTile(tile);
      }
    };

    const handleTile = (tile: HeifTileReady) => {
      if (tileRequests.signal.aborted || backendComplete) return;
      const received = progress?.receive(tile);
      if (received && !received.accepted) return;
      if (received?.first) {
        if (recordDraw) mark?.("heif:first-tile-ready", { x: tile.x, y: tile.y });
        if (__OXY_DEBUG__) debug?.mark("first-tile-ready", {
          x: tile.x,
          y: tile.y,
          progress: received.snapshot,
        });
      }
      tileQueue.push(tile);
      pumpTileQueue();
    };

    const handleStatus = (event: HeifStatusEvent) => {
      if (tileRequests.signal.aborted || presented || (backendComplete && event.status === "complete")) return;
      // Backend completion closes the event stream. Browser reads and draws
      // may still fail, so only a verified presentation can report Full.
      if (event.status !== "complete") onStatus(event.status, event.diagnostics ?? undefined);
      mark?.(`heif:backend-${event.status}`, { diagnostics: event.diagnostics });
      if (__OXY_DEBUG__) {
        debug?.mark(`backend-${event.status}`, {
          message: event.message,
          diagnostics: event.diagnostics,
        });
      }
      if (event.status === "complete") {
        backendComplete = true;
        backendDiagnostics = event.diagnostics ?? undefined;
        progress?.finishReceiving();
        maybeComplete();
      } else if (event.status === "failed" || event.status === "cancelled") {
        tileQueue.length = 0;
        tileRequests.abort();
        setLayer("hidden");
        if (firstPaintFrame !== undefined) cancelAnimationFrame(firstPaintFrame);
        if (completionPaintFrame !== undefined) cancelAnimationFrame(completionPaintFrame);
        if (__OXY_DEBUG__) {
          if (event.status === "cancelled") debug?.cancel(detail?.());
          else debug?.fail(event.message ?? "HEIF backend decode failed", detail?.());
        }
      }
    };

    const start = async () => {
      if (skipPreload()) return;
      mark?.("heif:listen-start");
      // Either registration can finish after disposal or its sibling's
      // failure. Take ownership as soon as each handle arrives.
      const registered = (stop: () => void) => {
        if (tileRequests.signal.aborted) stop();
        else unlisten.push(stop);
      };
      await Promise.all([
        listen<HeifTileReady>("heif-tile-ready", ({ payload }) => {
          if (tileRequests.signal.aborted || payload.generation !== generation) return;
          if (!sessionId) pendingTiles.push(payload);
          else if (payload.sessionId === sessionId) handleTile(payload);
        }).then(registered),
        listen<HeifStatusEvent>("heif-decode-status", ({ payload }) => {
          if (tileRequests.signal.aborted || payload.generation !== generation) return;
          if (!sessionId) pendingStatuses.push(payload);
          else if (payload.sessionId === sessionId) handleStatus(payload);
        }).then(registered),
      ]);
      if (disposed || skipPreload()) return;
      if (__OXY_DEBUG__) debug?.mark("listeners-ready");
      requested = true;
      const presentation = await startHeifFull(
        asset.path,
        generation,
        displaySharpening,
        tileRequests.signal,
        priority,
        priority === "loupe" ? {
          hasThumbnail: Boolean(getFolderThumbnail(asset)),
          receive: receiveBase,
        } : undefined,
      );
      if (presentation.delivery === "artifact") {
        const result = presentation.result;
        if (priority === "preload") stopListeners();
        if (disposed || skipPreload(result)) {
          if (result.resource) releaseUnretainedMediaResource(result.resource.resourceId);
          return;
        }
        setCachedImage({ identity: memoryKey, generation, result });
        mark?.("heif:full-cache-hit", { width: result.width, height: result.height });
        // Geometry is committed with visible pixels in the image load handler.
        if (__OXY_DEBUG__) debug?.complete({ artifact: true });
        return;
      }
      const session = presentation.session;
      if (disposed) {
        await cancelHeifDecode(session.id);
        return;
      }
      sessionId = session.id;
      sessionSize = session;
      // Events can beat the session reply. Don't size a full canvas or start
      // buffered reads for a session that already stopped.
      const stopped = pendingStatuses.find((event) => event.sessionId === session.id
        && (event.status === "failed" || event.status === "cancelled"));
      if (stopped) {
        handleStatus(stopped);
        return;
      }
      if (skipPreload(session)) return;
      progress = new HeifTileProgressTracker(
        session.expectedTiles
          ?? expectedHeifTiles(session.width, session.height, session.tileSize),
      );
      const canvas = canvasRef.current;
      if (canvas) {
        canvas.width = session.width;
        canvas.height = session.height;
        if (perf && canvas.width && canvas.height && session.status !== "failed" && session.status !== "cancelled") {
          recordDraw = trackLoupeTiles(canvas, generation);
          mark?.("heif:session-ready", {
            width: session.width, height: session.height, tileSize: session.tileSize, expectedTiles: progress.expected,
          });
        }
      }
      // A session describes pending pixels; it must not move the focus overlay.
      if (__OXY_DEBUG__) {
        debug?.mark("session-ready", {
          sessionId: session.id,
          width: session.width,
          height: session.height,
          tileSize: session.tileSize,
          expectedTiles: progress?.expected,
          backend: session.backend,
          acceleration: session.acceleration,
          status: session.status,
        });
      }
      onStatus(session.status);
      pendingTiles
        .filter((tile) => tile.sessionId === session.id)
        .forEach(handleTile);
      pendingStatuses
        .filter((event) => event.sessionId === session.id)
        .forEach(handleStatus);
    };
    // Defer one microtask so React StrictMode can dispose its throwaway effect,
    // but do not gate backend/session creation on a paint frame. A hidden or
    // temporarily occluded packaged WebView may suspend requestAnimationFrame;
    // full-detail HEIF work must still start independently of preview painting.
    queueMicrotask(() => {
      if (disposed) return;
      void start()
        .catch((error) => {
          tileRequests.abort();
          stopListeners();
          if (disposed) return;
          mark?.(requested ? "heif:start-failed" : "heif:listen-failed");
          onStatus("failed");
          if (__OXY_DEBUG__) debug?.fail(error, detail?.());
        });
    });

    return () => {
      disposed = true;
      if (requested) mark?.("heif:cleanup");
      endBase.current = undefined;
      clearBase();
      tileRequests.abort();
      tileQueue.length = 0;
      if (firstPaintFrame !== undefined) cancelAnimationFrame(firstPaintFrame);
      if (completionPaintFrame !== undefined) cancelAnimationFrame(completionPaintFrame);
      stopListeners();
      if (sessionId) void cancelHeifDecode(sessionId);
      if (__OXY_DEBUG__) debug?.cancel(detail?.());
    };
  }, [
    recovery,
    priority,
    onPresentationReady,
    asset.id,
    asset.modifiedAtMs,
    asset.path,
    memoryKey,
    displaySharpening,
    onImageSize,
    onStatus,
  ]);

  return <>
    <div ref={baseHost} style={{ display: "contents" }} />
    <canvas key={memoryKey} className="loupe__heif-canvas" ref={canvasRef}
      style={{ visibility: layer === "hidden" ? "hidden" : "visible" }} />
    <div ref={memoryHostRef} style={{ display: "contents" }} />
    {visibleCachedImage ? <img
      key={visibleCachedImage.url}
      className="loupe__heif-canvas"
      src={visibleCachedImage.url}
      alt=""
      draggable={false}
    /> : null}
    {pendingCachedImage ? <img
      key={pendingCachedImage.url}
      className="loupe__heif-canvas"
      style={{ visibility: "hidden" }}
      src={pendingCachedImage.url}
      alt=""
      draggable={false}
      onError={() => {
        perfMark("heif:artifact-failed", { assetName: asset.name, generation: cachedImage?.generation });
        setCachedImage(undefined);
        onStatus("failed");
      }}
      onLoad={(event) => {
        const size = { width: event.currentTarget.naturalWidth, height: event.currentTarget.naturalHeight };
        if (priority === "preload" && (getBrowserImageDrawable(memoryKey) || !fitsPreload(asset, size, cachedImage?.generation))) {
          // The mounted candidate owns this lease until the layout cleanup.
          setCachedImage(undefined);
          onStatus("cancelled");
          return;
        }
        markBrowserImageReady(memoryKey, size, event.currentTarget, pendingCachedImage.resource?.resourceId);
        endBase.current?.();
        setDisplayedCachedImage(cachedImage);
        onImageSize({ width: pendingCachedImage.width, height: pendingCachedImage.height });
        onStatus("complete");
        onArtifactDisplayed?.();
        onPresentationReady?.();
        perfMark("image:loaded", {
          assetName: asset.name,
          generation: cachedImage?.generation,
          large: true,
          stage: "full",
          renderLevel: "full",
          width: pendingCachedImage.width,
          height: pendingCachedImage.height,
        });
      }}
    /> : null}
  </>;
}
