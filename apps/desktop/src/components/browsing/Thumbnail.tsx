import { createPortal } from "react-dom";
import { Play } from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { useEffect, useEffectEvent, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  generatedPreview,
  isTauri,
  previewUrl,
  renewMediaResource,
} from "@/lib/api";
import {
  browserImageSourceWhenEnabled,
  getBrowserImageSize,
  firstReadyBrowserImage,
  markBrowserImageReady,
  touchBrowserImage,
  discardBrowserImageResource,
} from "@/lib/cache/browserImageCache";
import { previewRequestSignal, retainPreviewRequest } from "@/lib/preview/previewRequestLifetime";
import { isPerfActive, perfMark } from "@/lib/diagnostics/perfProbe";
import { lastMediaRelease, retainMediaResource, releaseUnretainedMediaResource } from "@/lib/cache/mediaResourceLease";
import { noteFullRenewal, noteSelectedFullDecode, releasedFullPreload, useImageProjection } from "@/lib/projection/imageProjection";
import {
  assetRenderQueryKey,
  imageSourceKey,
  renderMethodKey,
  renderPlan,
  type RenderMethod,
} from "@/lib/preview/preview";
import { beginPreviewDebug, type PreviewDebugHandle } from "@/lib/diagnostics/previewDebug";
import { previewContentStyles, validPreviewGeometry, type DisplayedPreviewSize } from "@/lib/preview/previewGeometry";
import { nextProgressiveStage } from "@/lib/preview/progressiveImage";
import { rawPreviewStatus, type RawPreviewStatus } from "@/lib/media/rawPreview";
import {
  getFolderThumbnail, joinFolderThumbnailLoad, preloadFolderThumbnail, useFolderThumbnail, type FolderThumbnail,
} from "@/lib/cache/folderThumbnailCache";
import type {
  AssetSummary,
  PreviewPriority,
  PreviewResult,
  RenderLevel,
} from "@/types";

interface ThumbnailProps {
  crossFolder?: boolean;
  asset: AssetSummary;
  enabled?: boolean;
  large?: boolean;
  mirror?: HTMLElement | null;
  priority?: PreviewPriority;
  rank?: number;
  onContextMenu?: React.MouseEventHandler<HTMLDivElement>;
  onImageLoad?: (size: DisplayedPreviewSize) => void;
  onFullReady?: () => void;
  onRawPreviewStatus?: (status: RawPreviewStatus) => void;
  onPreviewError?: (error: string | undefined) => void;
}

interface DisplayedImage {
  assetId: string;
  source: string;
  resourceId?: string;
  size?: DisplayedPreviewSize;
  renderLevel?: RenderLevel;
}

function hashSeed(value: string) {
  let seed = 0;
  for (let index = 0; index < value.length; index += 1) {
    seed = (seed * 31 + value.charCodeAt(index)) % 360;
  }
  return seed;
}

function generatedLevel(method: RenderMethod | undefined): RenderLevel | undefined {
  return method?.type === "generatedImage" ? method.requestLevel : undefined;
}

function keepFolderCopy(asset: AssetSummary, source: string, result?: PreviewResult, onFailure?: () => void) {
  // The folder transfer may outlive both this mount and the general image cache.
  const id = result?.resource?.resourceId;
  const release = id ? retainMediaResource(id) : undefined;
  void preloadFolderThumbnail(asset, source, result?.geometry)
    .finally(release)
    .then(() => { if (getFolderThumbnail(asset)) discardBrowserImageResource(source); })
    .catch((error) => {
      if (error?.name === "AbortError") return;
      onFailure?.();
      console.warn(`[OxyPreview] thumbnail retention failed for ${asset.name}`, error);
    });
}

// A replacement must take its lease on the first commit. Clearing a previous
// failure in an effect lets the unused-projection cleanup release the new URL.
function useImageFailure(assetId: string, source: string | undefined) {
  const [failure, setFailure] = useState<{ assetId: string; source?: string }>();
  const failed = failure?.assetId === assetId && failure.source === source;
  if (failure && !failed) setFailure(undefined);
  return [failed, () => setFailure({ assetId, source })] as const;
}

function useReportLoad(asset: AssetSummary, large: boolean, directSource?: string) {
  const reportedLoads = useRef<Set<string> | null>(null);
  return (size: { width: number; height: number }, loadedSource: string, loadedLevel: RenderLevel) => {
    if (!isPerfActive()) return;
    reportedLoads.current ??= new Set();
    const reportKey = `${asset.id}\u0000${loadedSource}\u0000${loadedLevel}`;
    if (reportedLoads.current.has(reportKey)) return;
    reportedLoads.current.add(reportKey);
    perfMark("image:loaded", {
      assetName: asset.name,
      large,
      stage: directSource ? "direct" : loadedLevel,
      renderLevel: loadedLevel,
      width: size.width,
      height: size.height,
    });
  };
}

export function Thumbnail(props: ThumbnailProps) {
  const folderThumbnail = useFolderThumbnail(props.asset);
  // Only shortcut a warm virtual mount. Keep the original request and lease
  // effects together when a cold mount finishes copying its native image.
  const [mountedWarm] = useState(Boolean(folderThumbnail));
  if (mountedWarm && folderThumbnail && !props.large && !props.crossFolder
    && !props.onImageLoad && !props.onPreviewError) {
    return <RetainedThumbnail {...props} folderThumbnail={folderThumbnail} />;
  }
  return <ProgressiveThumbnail {...props} folderThumbnail={folderThumbnail} />;
}

function RetainedThumbnail({
  asset, folderThumbnail, enabled = true, priority, mirror, onContextMenu,
}: ThumbnailProps & { folderThumbnail: FolderThumbnail }) {
  const preview = useImageProjection(asset.path, "thumbnail");
  useReleaseUnusedProjection(preview?.result, undefined, folderThumbnail, !enabled && priority === "nearby", "");
  const { width, height, geometry, url } = folderThumbnail;
  const reportLoad = useReportLoad(asset, false);
  useLayoutEffect(() => {
    reportLoad(folderThumbnail, url, "thumbnail");
  }, [asset.id, folderThumbnail, url]);
  return (
    <ThumbnailSurface asset={asset} mirror={mirror} onContextMenu={onContextMenu}
      visibleImage={{ assetId: asset.id, source: url, size: { width, height, geometry } }} />
  );
}

function ProgressiveThumbnail({
  folderThumbnail,
  crossFolder = false,
  asset,
  enabled = true,
  large = false,
  mirror,
  priority = "visible",
  rank = 0,
  onContextMenu,
  onImageLoad,
  onFullReady,
  onRawPreviewStatus,
  onPreviewError,
}: ThumbnailProps & { folderThumbnail?: FolderThumbnail }) {
  const [loaded, setLoaded] = useState<{ assetId: string; mode: "preview" | "full" }>();
  const [displayedImage, setDisplayedImage] = useState<DisplayedImage>();
  const imageDebug = useRef<{ source: string; handle: PreviewDebugHandle } | undefined>(undefined);
  const plan = useMemo(
    () => renderPlan(asset.kind, large ? "loupe" : "thumbnail"),
    [asset.kind, large],
  );
  const previewStep = plan[0];
  const fullStep = plan.find((step) => step.level === "full");
  const previewMethod = previewStep.method;
  // History uses a fit-to-view HEIF preview; tile sessions belong to the Loupe.
  const fullMethod: RenderMethod | undefined = crossFolder && fullStep?.method.type === "heifFull"
    ? { type: "generatedImage", requestLevel: "preview" } : fullStep?.method;
  const previewLevel = generatedLevel(previewMethod);
  const fullLevel = generatedLevel(fullMethod);
  const previewMethodIdentity = renderMethodKey(previewMethod);
  const fullMethodIdentity = fullMethod ? renderMethodKey(fullMethod) : undefined;
  const distinctFullLevel = fullMethodIdentity !== previewMethodIdentity ? fullLevel : undefined;
  const previewProjection = useImageProjection(asset.path, previewLevel);
  const fullProjection = useImageProjection(asset.path, distinctFullLevel);
  const ownsFullDetailStage = asset.kind === "raw"
    || (asset.kind === "heif" && fullMethod?.type === "generatedImage");
  const directSource = useMemo(
    () => previewMethod.type === "originalImage" ? previewUrl(asset) : undefined,
    [asset, previewMethod.type],
  );
  const requestPriority = large ? "loupe" : priority;
  const previewKey = [...assetRenderQueryKey(asset, previewMethod), ...(crossFolder ? ["people-history"] : [])];
  const fullKey = fullMethod ? [...assetRenderQueryKey(asset, fullMethod), ...(crossFolder ? ["people-history"] : [])] : undefined;
  const previewLifetimeKey = JSON.stringify(previewKey);
  const fullLifetimeKey = fullKey ? JSON.stringify(fullKey) : undefined;
  useLayoutEffect(() => {
    if (!enabled || large || !previewLevel || folderThumbnail) return;
    return retainPreviewRequest(previewLifetimeKey);
  }, [enabled, large, previewLevel, previewLifetimeKey, folderThumbnail]);
  useLayoutEffect(() => {
    if (!enabled || !large || !distinctFullLevel || !fullLifetimeKey) return;
    return retainPreviewRequest(fullLifetimeKey);
  }, [enabled, large, distinctFullLevel, fullLifetimeKey]);
  const previewQuery = useQuery({
    queryKey: previewKey,
    queryFn: async ({ signal }) => {
      const requestSignal = previewRequestSignal(previewLifetimeKey, signal);
      // The native request may have finished while the folder copy is still
      // decoding. Only join that transfer, leaving queued native work promotable.
      const transfer = !large && !crossFolder && previewLevel === "thumbnail"
        ? joinFolderThumbnailLoad(asset, requestSignal) : undefined;
      if (transfer) {
        try {
          await transfer;
          return "folder";
        } catch (error) {
          // A retired source must not reopen. A failed read can retry natively.
          const aborted = error && typeof error === "object" && "name" in error && error.name === "AbortError";
          if (requestSignal.aborted || aborted || getFolderThumbnail(asset)) return "folder";
        }
      }
      await generatedPreview(
        asset,
        previewLevel ?? previewStep.level,
        requestSignal,
        requestPriority,
        rank,
        crossFolder,
      );
      // The projection store owns image data; null records successful query
      // completion without React Query treating undefined as a failed request.
      return null;
    },
    enabled: enabled && !large && !folderThumbnail && isTauri() && Boolean(previewLevel),
    // A folder-only hit must not suppress a new request after the copy is discarded.
    staleTime: query => query.state.data === "folder" ? 0 : Infinity,
    retry: 0,
  });
  const fullQuery = useQuery({
    queryKey: fullMethod
      ? fullKey!
      : ["asset-render", asset.id, asset.modifiedAtMs, "no-full-image"],
    queryFn: async ({ signal }) => {
      const requestSignal = previewRequestSignal(fullLifetimeKey!, signal);
      const result = await generatedPreview(
        asset,
        distinctFullLevel ?? "full",
        requestSignal,
        "loupe",
        rank,
        crossFolder,
      );
      // An Interim reply settles the query before the native upgrade ends.
      // Its shared signal aborts only after the last subscriber leaves.
      return asset.kind === "raw" && result?.satisfaction === "interim" ? requestSignal : null;
    },
    enabled: enabled
      && isTauri()
      && large
      && Boolean(distinctFullLevel),
    // A late terminal projection may already have completed the upgrade.
    staleTime: query => query.state.data?.aborted && fullProjection?.status === "ready"
      && fullProjection.result?.satisfaction === "interim" ? 0 : Infinity,
    retry: 0,
  });
  const refetchPreview = previewQuery.refetch;
  const refetchFull = fullQuery.refetch;
  const previewSource = previewProjection?.result;
  const fullSource = fullProjection?.result;
  // A failed base must stay excluded while Full loads, even if Full also
  // fails. A different registration for either stage can still recover it.
  const baseUrl = directSource ?? previewSource?.url;
  const [baseFailed, failBase] = useImageFailure(asset.id, baseUrl);
  const [fullImageFailed, failFull] = useImageFailure(asset.id, fullSource?.url);
  const preview = !baseFailed && previewSource?.url ? previewSource : undefined;
  const preparedSource = firstReadyBrowserImage([
    !fullImageFailed ? fullSource?.url : undefined,
    !baseFailed ? baseUrl : undefined,
  ]);
  const resourceForSource = (url: string | undefined) => [previewSource, fullSource]
    .find((result) => result?.url === url)?.resource?.resourceId;
  const preparedResourceId = resourceForSource(preparedSource);
  const preparedResult = [previewSource, fullSource].find((result) => result?.url === preparedSource);
  const preparedGeometry = preparedResult
    ? validPreviewGeometry(preparedResult.geometry, preparedResult) : undefined;
  const preparedSize = preparedSource ? getBrowserImageSize(preparedSource) : undefined;
  const nativeImage = displayedImage?.assetId === asset.id
    ? displayedImage
    : preparedSource
      ? { assetId: asset.id, source: preparedSource, resourceId: preparedResourceId, renderLevel: preparedResult?.renderLevel,
          size: preparedSize ? { ...preparedSize, geometry: preparedGeometry } : undefined }
      : undefined;
  const retainedImage: DisplayedImage | undefined = folderThumbnail ? {
    assetId: asset.id,
    source: folderThumbnail.url,
    size: { width: folderThumbnail.width, height: folderThumbnail.height, geometry: folderThumbnail.geometry },
  } : undefined;
  const retainingFullImage = large && ownsFullDetailStage && loaded?.assetId === asset.id && loaded.mode === "full";
  // Retain the pixels' own level across projection replacement. An Interim
  // full JPEG remains the visible preview while the final descriptor decodes.
  const showingFull = large && nativeImage && (nativeImage.renderLevel === "preview" || nativeImage.renderLevel === "full"
    || retainingFullImage || nativeImage.source === fullSource?.url || nativeImage.source === directSource);
  const visibleImage = showingFull ? nativeImage : retainedImage ?? nativeImage;
  // If Full was the first available stage, a later thumbnail must not
  // unmount its decoding image. When both arrive together, start small.
  const candidate = enabled && large && !visibleImage && !fullImageFailed && fullSource?.url
    ? `${fullLifetimeKey}\0${fullSource.url}` : undefined;
  const [firstFull, setFirstFull] = useState(preview ? undefined : candidate);
  const decodingFull = !preview || firstFull === candidate ? candidate : undefined;
  if (firstFull !== decodingFull) setFirstFull(decodingFull);
  const generatedSource = decodingFull ? fullSource : nextProgressiveStage(Boolean(visibleImage), [
    preview,
    !fullImageFailed ? fullSource : undefined,
  ]);
  const retainedBaseIsEnough = folderThumbnail && (!large || (!directSource && generatedSource?.renderLevel !== "full" && generatedSource?.renderLevel !== "preview"));
  const retainBetterImage = retainingFullImage && generatedSource?.satisfaction === "interim";
  const original = baseFailed ? undefined : directSource;
  const sourceCandidate = retainedBaseIsEnough || retainBetterImage ? undefined : original ?? generatedSource?.url;
  // Explicitly disabled consumers can still paint retained decoded images.
  const source = browserImageSourceWhenEnabled(sourceCandidate, enabled);
  const failed = (baseFailed || fullImageFailed) && !source && !visibleImage;
  useEffect(() => {
    const error = large ? fullQuery.error : previewQuery.error;
    onPreviewError?.(error ? String(error) : failed || fullImageFailed ? "照片预览解码失败" : undefined);
  }, [large, fullQuery.error, previewQuery.error, failed, fullImageFailed, onPreviewError]);
  const debugResourceLabel = directSource
    ? "original"
    : generatedSource?.renderLevel ?? previewStep.level;
  // A rejected neighbor may still have a projection but no native pin.
  // Submit the selection immediately. Only its old URL needs confirmation.
  const releasedFull = releasedFullPreload(fullProjection);
  const [confirmedFull, setConfirmedFull] = useState<string>();
  const waitForLease = releasedFull && releasedFull !== confirmedFull && source === fullSource?.url;
  const pendingSource = !waitForLease && source !== visibleImage?.source ? source : undefined;
  // A rapid return can see an old URL before the native reply. Keep the
  // request and its lease active. Gate only reads of a relinquished URL.
  const thumbnailId = !large && !crossFolder && pendingSource && generatedSource?.renderLevel === "thumbnail"
    ? generatedSource.resource?.resourceId : undefined;
  const lastRelease = thumbnailId ? lastMediaRelease(thumbnailId) : undefined;
  const [confirmedRelease, setConfirmedRelease] = useState<symbol>();
  const waitForThumbnail = lastRelease && lastRelease !== confirmedRelease;
  const confirmThumbnail = useEffectEvent((ids: string[], live: (boolean | undefined)[]) => {
    if (!thumbnailId || !waitForThumbnail) return;
    // An IPC error still allows the original direct-read fallback.
    const index = ids.indexOf(thumbnailId);
    if (index >= 0 && live[index] !== false) setConfirmedRelease(lastRelease);
  });
  // The folder owns offscreen thumbnail pixels after this mount leaves.
  // A visible or selected card can read a fresh native image immediately.
  const [failedCopy, setFailedCopy] = useState<string>();
  const nearbyCopy = enabled && !waitForThumbnail && !large && !crossFolder && requestPriority === "nearby"
    && pendingSource && pendingSource !== failedCopy && generatedSource?.renderLevel === "thumbnail"
    && generatedSource.resource && isTauri() ? generatedSource : undefined;
  // Remounting can race replacement of an expired projection. Keep its lease,
  // but don't retry the failed URL in an offscreen image during that request.
  const waitForRefresh = requestPriority === "nearby" && failedCopy && pendingSource === failedCopy
    && previewQuery.isFetching;
  useLayoutEffect(() => {
    if (!nearbyCopy) return;
    let active = true;
    keepFolderCopy(asset, nearbyCopy.url, nearbyCopy, () => {
      if (active) setFailedCopy(nearbyCopy.url);
    });
    return () => { active = false; };
  }, [asset, nearbyCopy]);
  const lateBase = decodingFull && preview?.url && preview.url !== pendingSource
    && preview.renderLevel === "thumbnail"
    ? preview : undefined;
  useLayoutEffect(() => {
    // Join the filmstrip transfer or start the folder copy ourselves.
    // useFolderThumbnail exposes its pixels only while Full is still pending.
    if (lateBase) keepFolderCopy(asset, lateBase.url, lateBase);
  }, [asset, lateBase]);
  useLayoutEffect(() => {
    if (large && pendingSource) perfMark("image:source-committed", {
      assetName: asset.name, renderLevel: debugResourceLabel,
    });
  }, [asset.name, debugResourceLabel, large, pendingSource]);
  // A full result may arrive before the thumbnail has painted. Keep that
  // descriptor leased while the lower stage loads, or advancing to full would
  // refetch an already released original and repeat its browser decode.
  const fullId = enabled && large && !fullImageFailed ? fullSource?.resource?.resourceId : undefined;
  const resourceIds = [visibleImage?.resourceId, pendingSource ? resourceForSource(pendingSource) : undefined, fullId]
    .filter((id): id is string => Boolean(id));
  const resourceIdentity = [...new Set(resourceIds)].sort().join("\u0000");
  useReleaseUnusedProjection(previewSource, fullSource, folderThumbnail, !enabled && requestPriority === "nearby", resourceIdentity);

  const reportLoad = useReportLoad(asset, large, directSource);
  const reportImageLoaded = (
    size: { width: number; height: number },
    result: PreviewResult | undefined,
    loadedSource: string,
  ) => {
    const loadedLevel = result && result === fullSource && result.satisfaction !== "interim"
      ? fullStep?.level ?? "full"
      : previewStep.level;
    reportLoad(size, loadedSource, loadedLevel);
  };

  // A pending thumbnail can become visible while renewal is in flight.
  // Preserve its displayed pixels and keep the lease group across that commit.
  const skipExpiredBase = useEffectEvent((id: string) => {
    if (distinctFullLevel && pendingSource === baseUrl && preview?.resource?.resourceId === id) failBase();
  });
  useLayoutEffect(() => {
    const ids = resourceIdentity ? resourceIdentity.split("\u0000") : [];
    if (ids.length === 0) return;
    const releases = ids.map(retainMediaResource);
    let disposed = false;
    let recovering = false;
    const renew = async () => {
      if (recovering) return;
      const live = await Promise.all(ids.map((id) => renewMediaResource(id).catch(() => undefined)));
      if (disposed) return;
      if (!large) confirmThumbnail(ids, live);
      if (fullId) noteFullRenewal(fullId, Boolean(live[ids.indexOf(fullId)]));
      if (releasedFull && live[ids.indexOf(releasedFull)]) setConfirmedFull(releasedFull);
      if (live.every(Boolean)) return;
      // A bounded registry may evict an unmounted/expired descriptor while its
      // managed file remains valid. Re-enter Rust so it can register a fresh
      // current-process resource instead of retrying the immutable stale URL.
      // Keep stale displayed pixels until the replacement loads, and recover
      // only once per descriptor set instead of retrying its immutable URL.
      if (large) {
        for (const [index, id] of ids.entries()) {
          if (!live[index] && id !== fullId) skipExpiredBase(id);
        }
        // Only a failed renewal of Full itself warrants a Full request.
        if (!fullId || live[ids.indexOf(fullId)]) return;
      }
      recovering = true;
      if (large) await refetchFull({ cancelRefetch: false });
      else await refetchPreview();
    };
    void renew();
    const timer = window.setInterval(() => void renew(), 10_000);
    return () => {
      disposed = true;
      window.clearInterval(timer);
      releases.forEach((release) => release());
    };
  }, [fullId, large, refetchFull, refetchPreview, resourceIdentity, releasedFull]);

  useEffect(() => {
    if (!source) return;
    let disposed = false;

    // Deferring one microtask suppresses React StrictMode's throwaway effect
    // cycle, keeping development timing output one-to-one with real loads.
    queueMicrotask(() => {
      if (disposed || imageDebug.current?.source === source) return;
      const handle = __OXY_DEBUG__
        ? beginPreviewDebug({
            assetName: asset.name,
            stage: directSource ? "image-direct" : "image-decode",
            priority: requestPriority,
            resourceKey: `image:${source}`,
            resourceLabel: debugResourceLabel,
          })
        : undefined;
      if (!handle) return;
      imageDebug.current = { source, handle };
      handle.start();
    });

    return () => {
      disposed = true;
      if (imageDebug.current?.source !== source) return;
      imageDebug.current.handle.cancel();
      imageDebug.current = undefined;
    };
  }, [asset.name, debugResourceLabel, directSource, source]);

  useEffect(() => {
    imageDebug.current?.handle.updatePriority(requestPriority);
  }, [requestPriority]);

  useLayoutEffect(() => {
    if (!folderThumbnail || visibleImage?.source !== folderThumbnail.url) return;
    const size = { width: folderThumbnail.width, height: folderThumbnail.height, geometry: folderThumbnail.geometry };
    reportImageLoaded(size, undefined, folderThumbnail.url);
    onImageLoad?.(size);
  }, [folderThumbnail, onImageLoad, visibleImage?.source]);

  useLayoutEffect(() => {
    if (!preparedSource) return;
    // A cache-ready image paints without the pending image's onLoad handler.
    // Retain that displayed source locally: projection updates and LRU eviction
    // may drop the shared cache entry while this DOM image is still visible.
    // Otherwise React reuses it as a hidden pending image with the same src,
    // which does not reliably fire another load event to reveal it again.
    setDisplayedImage((current) => current?.assetId === asset.id
      ? current
      : { assetId: asset.id, source: preparedSource, resourceId: preparedResourceId, renderLevel: preparedResult?.renderLevel,
          size: preparedSize ? { ...preparedSize, geometry: preparedGeometry } : undefined });
  }, [asset.id, preparedResourceId, preparedSource, preparedSize, preparedGeometry, preparedResult?.renderLevel]);

  useLayoutEffect(() => {
    if (!preparedSize || visibleImage?.source !== preparedSource) return;
    if (preparedSource) touchBrowserImage(preparedSource);
    // Virtualized thumbnails must refresh their LRU position when revisited,
    // even while cold resource loading is paused during active scrolling.
    if (!large) return;
    const preparedResult = fullSource?.url === preparedSource
      ? fullSource
      : previewSource?.url === preparedSource
        ? previewSource
        : undefined;
    if (preparedSource) reportImageLoaded(preparedSize, preparedResult, preparedSource);
    onImageLoad?.({ ...preparedSize, geometry: visibleImage?.size?.geometry });
    if (!ownsFullDetailStage || (previewSource?.url !== preparedSource && fullSource?.url !== preparedSource)) return;
    setLoaded((current) => current?.assetId === asset.id
      ? current
      : { assetId: asset.id, mode: fullSource?.url === preparedSource && fullSource?.satisfaction !== "interim" ? "full" : "preview" });
  }, [
    asset.id,
    asset.kind,
    large,
    onImageLoad,
    ownsFullDetailStage,
    visibleImage?.source,
    visibleImage?.size?.geometry,
    preparedSize,
    preparedSource,
    fullSource,
    previewSource?.url,
  ]);

  useEffect(() => {
    // The RAW full-detail endpoint can deliberately reuse the already-loaded
    // embedded JPEG. No second image load event fires when the path is equal.
    if (
      loaded?.assetId === asset.id
      && loaded.mode === "preview"
      && fullSource?.path
      && fullSource.satisfaction !== "interim"
      && fullSource.path === previewSource?.path
    ) {
      setLoaded({ assetId: asset.id, mode: "full" });
    }
  }, [asset.id, fullSource?.path, fullSource?.satisfaction, loaded, previewSource?.path]);

  // Report the committed Full alongside its size. On a cache hit the new
  // selection can retain its next browser decode before the old owner leaves.
  useLayoutEffect(() => {
    if (!large || !visibleImage || !onFullReady) return;
    if (directSource === visibleImage.source
      || (fullSource?.url === visibleImage.source && fullSource.satisfaction !== "interim")) {
      onFullReady();
    }
  }, [large, visibleImage, fullSource, directSource, onFullReady]);

  useEffect(() => {
    // Windows/Linux HEIF status is owned by the tile canvas. macOS HEIF and
    // RAW own a file-backed full stage here.
    if (!onRawPreviewStatus || !large || !ownsFullDetailStage) return;
    onRawPreviewStatus(rawPreviewStatus({
      assetId: asset.id,
      loaded: ownsFullDetailStage && loaded?.assetId === asset.id && loaded.mode === "full"
        && (fullSource?.url !== visibleImage?.source || fullSource?.satisfaction === "interim")
        ? { assetId: asset.id, mode: "preview" } : loaded,
      fullError: fullQuery.isError || fullProjection?.status === "error" || fullImageFailed,
      fullSize: fullSource,
    }));
  }, [
    asset.id,
    asset.kind,
    fullSource?.height,
    fullSource?.width,
    fullSource?.url,
    fullSource?.satisfaction,
    visibleImage?.source,
    fullProjection?.status,
    fullQuery.isError,
    fullImageFailed,
    large,
    loaded,
    onRawPreviewStatus,
    ownsFullDetailStage,
  ]);

  const handleLoad = (
    size: { width: number; height: number },
    result: PreviewResult | undefined,
    image: HTMLImageElement,
  ) => {
    if (source) reportImageLoaded(size, result, source);
    const currentDebug = imageDebug.current;
    let debug: PreviewDebugHandle | undefined;
    if (currentDebug && currentDebug.source === source) debug = currentDebug.handle;
    if (!debug && source) {
      // A memory-cached image can finish before the effect above runs.
      debug = __OXY_DEBUG__
        ? beginPreviewDebug({
            assetName: asset.name,
            stage: directSource ? "image-direct" : "image-decode",
            priority: requestPriority,
            resourceKey: `image:${source}`,
            resourceLabel: debugResourceLabel,
          })
        : undefined;
      debug?.start();
      if (debug) imageDebug.current = { source, handle: debug };
    }
    debug?.complete();
    if (source) {
      markBrowserImageReady(source, size, image, result?.resource?.resourceId);
      if (large && !crossFolder && fullProjection && result === fullSource) {
        noteSelectedFullDecode(fullProjection, imageSourceKey(asset));
      }
      if (result?.renderLevel === "thumbnail" || (!large && directSource)) {
        keepFolderCopy(asset, source, result);
      }
    }
    if (ownsFullDetailStage && large && result?.renderLevel !== "thumbnail") {
      setLoaded({ assetId: asset.id, mode: result === fullSource && result?.satisfaction !== "interim" ? "full" : "preview" });
    }
    const displayedSize = { ...size, geometry: validPreviewGeometry(result?.geometry, size) };
    if (source) setDisplayedImage({ assetId: asset.id, source, resourceId: result?.resource?.resourceId, size: displayedSize, renderLevel: result?.renderLevel });
    onImageLoad?.(displayedSize);
  };

  const handleError = (result?: PreviewResult) => {
    perfMark("image:error", {
      assetName: asset.name,
      large,
      stage: directSource ? "direct" : (result?.renderLevel ?? previewStep.level),
    });
    const currentDebug = imageDebug.current;
    let debug: PreviewDebugHandle | undefined;
    if (currentDebug && currentDebug.source === source) debug = currentDebug.handle;
    if (!debug && source) {
      debug = __OXY_DEBUG__
        ? beginPreviewDebug({
            assetName: asset.name,
            stage: directSource ? "image-direct" : "image-decode",
            priority: requestPriority,
            resourceKey: `image:${source}`,
            resourceLabel: debugResourceLabel,
          })
        : undefined;
      debug?.start();
      if (debug) imageDebug.current = { source, handle: debug };
    }
    debug?.fail();
    if (source === fullSource?.url) failFull();
    if (source === baseUrl) failBase();
  };

  return (
    <ThumbnailSurface asset={asset} large={large} mirror={mirror} onContextMenu={onContextMenu}
      visibleImage={visibleImage} failed={failed}>
      {pendingSource && !nearbyCopy && !waitForRefresh && !waitForThumbnail ? (
        <img
          className="thumbnail__pending-image"
          key={`${asset.id}:${pendingSource}`}
          src={pendingSource}
          decoding="async"
          crossOrigin="anonymous"
          alt=""
          draggable={false}
          onError={() => handleError(generatedSource)}
          onLoad={(event) => {
            const image = event.currentTarget;
            const decodeStarted = isPerfActive() ? performance.now() : undefined;
            if (decodeStarted !== undefined && large) {
              const resource = performance.getEntriesByName(image.src, "resource").at(-1) as PerformanceResourceTiming | undefined;
              perfMark("image:load-event", {
                assetName: asset.name, renderLevel: debugResourceLabel,
                resource: resource ? {
                  startTime: resource.startTime, requestStart: resource.requestStart,
                  responseStart: resource.responseStart, responseEnd: resource.responseEnd,
                  duration: resource.duration, transferSize: resource.transferSize,
                  encodedBodySize: resource.encodedBodySize,
                  serverTiming: resource.serverTiming?.map(({ name, duration }) => ({ name, duration })),
                } : undefined,
              });
            }
            const ready = () => {
              // Selection/source replacement unmounts this keyed pending node.
              // A late decode must neither reveal nor retain the previous image.
              if (!image.isConnected) return;
              if (decodeStarted !== undefined && large) perfMark("image:decode-complete", {
                assetName: asset.name, renderLevel: debugResourceLabel,
                decodeAfterLoadMs: performance.now() - decodeStarted,
              });
              handleLoad({ width: image.naturalWidth, height: image.naturalHeight }, generatedSource, image);
            };
            if (large && image.decode) {
              void image.decode().then(ready, () => {
                if (image.isConnected) handleError(generatedSource);
              });
            } else ready();
          }}
        />
      ) : null}
    </ThumbnailSurface>
  );
}

function useReleaseUnusedProjection(
  previewSource: PreviewResult | undefined,
  fullSource: PreviewResult | undefined,
  folderThumbnail: FolderThumbnail | undefined,
  deferred: boolean,
  resourceIdentity: string,
) {
  // A warm remount reads the Blob only. The original transfer releases
  // its own descriptor, but a new, unused projection still needs cleanup.
  const copied = folderThumbnail && previewSource?.renderLevel === "thumbnail"
    && folderThumbnail.copiedFrom === previewSource.url;
  // A deferred overscan mount only observes the folder warmer's result.
  // It can see publication before the producer takes its transfer lease.
  const projectionResourceIdentity = deferred ? "" : [copied ? undefined : previewSource, fullSource]
    .map((result) => result?.resource?.resourceId).filter(Boolean).join("\u0000");
  useEffect(() => {
    if (!projectionResourceIdentity) return;
    const retained = new Set(resourceIdentity.split("\u0000"));
    for (const id of projectionResourceIdentity.split("\u0000")) {
      if (id && !retained.has(id)) releaseUnretainedMediaResource(id);
    }
  }, [projectionResourceIdentity, resourceIdentity]);
}

function ThumbnailSurface({
  asset, large, mirror, onContextMenu, visibleImage, failed, children,
}: Pick<ThumbnailProps, "asset" | "large" | "mirror" | "onContextMenu"> & {
  visibleImage?: DisplayedImage;
  failed?: boolean;
  children?: React.ReactNode;
}) {
  const seed = hashSeed(asset.name);
  const style = {
    "--thumb-hue": `${seed}`,
    "--thumb-hue-two": `${(seed + 72) % 360}`,
  } as React.CSSProperties;

  const visibleSize = visibleImage?.size;
  const contentStyles = visibleSize?.geometry
    ? previewContentStyles(visibleSize.geometry, visibleSize) : undefined;

  // Only the committed pixels belong in the navigator. Pending images,
  // decode callbacks and resource leases stay with the main view.
  const pixels = !visibleImage ? (
    <div className="thumbnail__fallback" aria-hidden="true">
      <span>{asset.extension}</span>
      <i />
    </div>
  ) : contentStyles ? (
    <div className="thumbnail__content-host">
      <div className="thumbnail__content" style={contentStyles.frame}>
        <img key={`${asset.id}:${visibleImage.source}`} src={visibleImage.source} crossOrigin="anonymous" decoding="async"
          style={contentStyles.image} alt="" draggable={false} />
      </div>
    </div>
  ) : (
    <img key={`${asset.id}:${visibleImage.source}`} src={visibleImage.source} crossOrigin="anonymous" decoding="async"
      alt="" draggable={false} />
  );

  return (
    <div
      className={`thumbnail ${large ? "thumbnail--large" : ""}`}
      style={style}
      aria-busy={!visibleImage && !failed}
      onContextMenu={onContextMenu}
    >
      {pixels}
      {mirror && createPortal(pixels, mirror)}
      {children}
      {asset.kind === "video" ? <span className="thumbnail__video"><Play size={11} fill="currentColor" />{asset.extension}</span> : null}
      {asset.kind === "raw" ? <span className="thumbnail__badge">RAW</span> : null}
    </div>
  );
}
