import { holdDirectoryWarmup } from "@/lib/preview/directoryWarmup";
import { isPerfActive } from "@/lib/diagnostics/perfProbe";
import { GlobalPersonBoxes } from "@/components/people/GlobalPersonBoxes";
import type { DisplayedPreviewSize } from "@/lib/preview/previewGeometry";
import {
  Check,
  Focus,
  LocateFixed,
  Minus,
  Plus,
  Settings2,
} from "lucide-react";
import { useQuery } from "@tanstack/react-query";
import { createPortal } from "react-dom";
import {
  useCallback,
  useEffect,
  useEffectEvent,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import {
  clampPan,
  clampZoom,
  fitSize,
  getNavigatorViewport,
  MAX_PIXEL_ZOOM_PERCENT,
  matchDisplayOrientation,
  nextCycleZoom,
  panByNavigatorDelta,
  panFromNavigatorPoint,
  pixelZoomPercent,
  pixelView,
  type LoupeView,
  resolveLoupeView,
  resolveLoupeSourceSize,
  zoomAtPoint,
  zoomForPixelPercent,
  type Point,
  type Size,
} from "@/lib/preview/loupe";
import { listenLoupeInput } from "@/lib/preview/loupeInput";
import { LAYOUT_SIZE_LIMITS } from "@/lib/ui/layoutSizing";
import { matchesAction } from "@/lib/ui/shortcuts";
import { listenShortcutInput } from "@/lib/ui/shortcutInput";
import { useViewerCommands } from "@/lib/hooks/useViewerCommands";
import { runWorkspaceCommand } from "@/lib/ui/viewerCommands";
import { getAssetDetails } from "@/lib/api";
import { focusRegionAnchor, mapFocusRegions } from "@/lib/ui/focusArea";
import type { MessageKey } from "@/lib/i18n";
import type { RawPreviewStatus } from "@/lib/media/rawPreview";
import { assetDetailsQueryKey, imageSourceKey, renderPlan } from "@/lib/preview/preview";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary, HeifDecodeStatus, NavigatorPosition } from "@/types";
import { AssetMetadataBadges } from "@/components/common/AssetMetadataBadges";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import { Filmstrip } from "@/components/browsing/Filmstrip";
import { useImageProjectionGeneration } from "@/lib/projection/imageProjection";
import { LoupePredecoder } from "./LoupePredecoder";
import { HeifTileCanvas } from "./HeifTileCanvas";
import { Thumbnail } from "@/components/browsing/Thumbnail";
import { ResizeHandle } from "@/components/browsing/ResizeHandle";

import { closeVideo, openGalleryVideo } from "@/lib/api";
import { VideoLoupe, type VideoLoupeProps } from "./VideoLoupe";

interface LoupeProps {
  sessionId?: string;
  assets: AssetSummary[];
  viewport?: ViewportAssets;
  heldAsset?: AssetSummary;
  heldIndex?: number;
  statusTarget?: HTMLElement | null;
  restoringActiveId?: string;
  total: number;
  fetchNextPage: () => void;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  keyboardSuppressed?: boolean;
  onAssetContextMenu: (event: React.MouseEvent, asset: AssetSummary) => void;
  onAssetDrag: (asset: AssetSummary) => void;
  t: (key: MessageKey) => string;
}

const positions: NavigatorPosition[] = ["top-left", "top-right", "bottom-left", "bottom-right"];
const DEFAULT_IMAGE_SIZE: Size = { width: 3, height: 2 };
const FITTED_VIEW = { zoom: 1, offset: { x: 0, y: 0 } };
const NAVIGATOR_MAX_SIZE: Size = { width: 156, height: 98 };
const rawStatusLabels = {
  loadingPreview: "rawLoadingPreview",
  developingFull: "rawDevelopingFull",
  fullFailed: "rawFullFailed",
} satisfies Record<Exclude<RawPreviewStatus["state"], "fullReady">, MessageKey>;

function cancelPendingFocus(view: LoupeView): LoupeView {
  return view.pendingFocus ? { ...view, pendingFocus: undefined } : view;
}

export function Loupe(props: LoupeProps | VideoLoupeProps) {
  return "videoId" in props ? <VideoLoupe key={props.videoId} {...props} /> : <GalleryLoupe {...props} />;
}

function useLoupeStep({ assets, viewport, active, heldIndex, hasNextPage, isFetchingNextPage, fetchNextPage }:
  Pick<LoupeProps, "assets" | "viewport" | "heldIndex" | "hasNextPage" | "isFetchingNextPage" | "fetchNextPage"> & { active: AssetSummary }) {
  const select = useWorkspaceStore((state) => state.select);
  const pendingStep = useRef<{ id: string; index: number }>(undefined);
  const stepSelection = useCallback((direction: -1 | 1) => {
    const index = viewport?.indexOf(active.id) ?? assets.indexOf(active);
    const nextIndex = index < 0 && heldIndex !== undefined
      ? Math.min(heldIndex, assets.length) + (direction < 0 ? -1 : 0)
      : index + direction;
    const next = viewport ? viewport.at(nextIndex) : assets[nextIndex];
    if (next) {
      pendingStep.current = undefined;
      select(next.id);
    } else if (viewport) {
      viewport.step(nextIndex);
    } else if (direction > 0 && (hasNextPage || isFetchingNextPage)) {
      pendingStep.current = { id: active.id, index: nextIndex };
      if (!isFetchingNextPage) fetchNextPage();
    }
  }, [active, assets, fetchNextPage, hasNextPage, heldIndex, isFetchingNextPage, select, viewport]);

  useEffect(() => {
    const pending = pendingStep.current;
    if (!pending) return;
    if (viewport || pending.id !== active.id) {
      pendingStep.current = undefined;
      return;
    }
    const next = assets[pending.index];
    if (next) {
      pendingStep.current = undefined;
      select(next.id);
    } else if (!hasNextPage && !isFetchingNextPage) {
      pendingStep.current = undefined;
    } else if (!isFetchingNextPage) {
      fetchNextPage();
    }
  }, [active.id, assets, fetchNextPage, hasNextPage, isFetchingNextPage, select, viewport]);

  return stepSelection;
}

function GalleryLoupe(props: LoupeProps) {
  const activeId = useWorkspaceStore(state => state.activeId);
  const listedIndex = useMemo(() => props.assets.findIndex(asset => asset.id === activeId), [props.assets, activeId]);
  const active = props.assets[listedIndex]
    ?? (props.heldAsset?.id === activeId ? props.heldAsset : undefined) ?? props.assets[0];
  if (!active) return null;
  if (active.kind !== "video") return <PhotoLoupe {...props} active={active} listedIndex={listedIndex} />;
  return <GalleryVideo key={`${props.sessionId}:${active.id}:${active.modifiedAtMs}:${active.sizeBytes}`} {...props} active={active} />;
}

function FilmstripResize({ targetRef, t }: { targetRef: React.RefObject<HTMLDivElement | null>; t: LoupeProps["t"] }) {
  const filmstripHeight = useWorkspaceStore(state => state.filmstripHeight);
  const setFilmstripHeight = useWorkspaceStore(state => state.setFilmstripHeight);
  return (
    <ResizeHandle
      axis="y"
      className="resize-handle--filmstrip"
      cssVariable="--filmstrip-height"
      defaultValue={LAYOUT_SIZE_LIMITS.filmstrip.defaultValue}
      direction={-1}
      label={t("resizeFilmstrip")}
      max={LAYOUT_SIZE_LIMITS.filmstrip.max}
      min={LAYOUT_SIZE_LIMITS.filmstrip.min}
      onCommit={setFilmstripHeight}
      targetRef={targetRef}
      value={filmstripHeight}
    />
  );
}

function GalleryVideo(props: LoupeProps & { active: AssetSummary }) {
  const { active, sessionId, keyboardSuppressed, t } = props;
  const loupeRef = useRef<HTMLDivElement>(null);
  const [session, setSession] = useState<number>();
  const [error, setError] = useState("");
  const [attempt, retry] = useState(0);
  const filmstripHeight = useWorkspaceStore(state => state.filmstripHeight);
  const settingsOpen = useWorkspaceStore(state => state.settingsOpen);
  const shortcuts = useWorkspaceStore(state => state.shortcuts);
  const back = () => useWorkspaceStore.getState().setView("grid");
  const step = useLoupeStep(props);
  const blocked = settingsOpen || keyboardSuppressed;
  const [file] = useState(active);
  useEffect(() => {
    const { activeId, select } = useWorkspaceStore.getState();
    if (activeId !== active.id && (!activeId || props.restoringActiveId !== activeId)) select(active.id);
  }, [active.id, props.restoringActiveId]);
  const unavailable = t("videoUnavailable");
  useEffect(() => {
    let alive = true;
    let opened: number | null;
    setError("");
    setSession(undefined);
    if (!sessionId) { setError(unavailable); return; }
    void openGalleryVideo(sessionId, file).then(id => {
      opened = id;
      if (!alive && id != null) void closeVideo(id).catch(() => {});
      else if (alive && id != null) setSession(id);
      else if (alive) setError(unavailable);
    }).catch(reason => { if (alive) setError(String(reason)); });
    return () => {
      alive = false;
      if (opened != null) void closeVideo(opened).catch(() => {});
    };
  }, [sessionId, file, attempt, unavailable]);
  useEffect(() => listenShortcutInput(event => {
    if (blocked || (event.target instanceof Element && event.target.closest("input,textarea,select,[contenteditable=true],[role=dialog],[role=menu]"))) return;
    if (matchesAction(event, shortcuts, "loupe.previousAsset")) { event.preventDefault(); step(-1); }
    else if (matchesAction(event, shortcuts, "loupe.nextAsset")) { event.preventDefault(); step(1); }
    else if ("key" in event && event.key === "Escape") { event.preventDefault(); back(); }
  }), [blocked, shortcuts, step]);
  const index = props.viewport?.indexOf(active.id) ?? props.assets.indexOf(active);
  return <div ref={loupeRef} className="loupe loupe--gallery-video" style={{ "--filmstrip-height": `${filmstripHeight}px` } as React.CSSProperties}>
    {session != null ? <VideoLoupe key={session} videoId={session} t={t} onBack={back}
      onStep={step} canGoBack={index > 0} canGoNext={props.viewport ? index < props.total - 1 : index < props.assets.length - 1 || props.hasNextPage}
      blocked={blocked} onRetry={() => retry(v => v + 1)} /> :
      <div className="loupe__stage">
        {error ? <div role="alert">{error} <button onClick={() => retry(v => v + 1)}>{t("videoRetry")}</button>
          <button onClick={back}>{t("videoBack")}</button></div> : t("videoOpening")}
      </div>}
    <FilmstripResize targetRef={loupeRef} t={t} />
    <Filmstrip active={active} assets={props.assets} viewport={props.viewport} nearbyPreviewAssets={[]} total={props.total}
      fetchNextPage={props.fetchNextPage} hasNextPage={props.hasNextPage} isFetchingNextPage={props.isFetchingNextPage}
      onAssetContextMenu={props.onAssetContextMenu} onAssetDrag={props.onAssetDrag} />
  </div>;
}

function PhotoLoupe({
  active,
  listedIndex,
  sessionId,
  assets,
  viewport,
  heldAsset,
  heldIndex,
  statusTarget,
  restoringActiveId,
  total,
  fetchNextPage,
  hasNextPage,
  isFetchingNextPage,
  keyboardSuppressed = false,
  onAssetContextMenu,
  onAssetDrag,
  t,
}: LoupeProps & { active: AssetSummary; listedIndex: number }) {
  const imageGeneration = useImageProjectionGeneration();
  const fullPredecodeCount = useWorkspaceStore((state) => state.fullPredecodeCount);
  const activeId = useWorkspaceStore((state) => state.activeId);
  const select = useWorkspaceStore((state) => state.select);
  const navigatorVisible = useWorkspaceStore((state) => state.navigatorVisible);
  const navigatorPosition = useWorkspaceStore((state) => state.navigatorPosition);
  const displaySharpening = useWorkspaceStore((state) => state.displaySharpening);
  const focusAreasVisible = useWorkspaceStore((state) => state.focusAreasVisible);
  const loupeMetadataVisible = useWorkspaceStore((state) => state.loupeMetadataVisible);
  const loupeControlsAutoHide = useWorkspaceStore((state) => state.loupeControlsAutoHide);
  const loupeWheelZoom = useWorkspaceStore((state) => state.loupeWheelZoom);
  const filmstripHeight = useWorkspaceStore((state) => state.filmstripHeight);
  const setNavigatorPosition = useWorkspaceStore((state) => state.setNavigatorPosition);
  const setLoupeControlsAutoHide = useWorkspaceStore((state) => state.setLoupeControlsAutoHide);
  const stageRef = useRef<HTMLDivElement>(null);
  const [navigatorImage, setNavigatorImage] = useState<HTMLDivElement | null>(null);
  const settingsRef = useRef<HTMLDivElement>(null);
  const settingsButtonRef = useRef<HTMLButtonElement>(null);
  const loupeRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ pointerId: number; start: Point; offset: Point } | undefined>(undefined);
  const navigatorDragRef = useRef<{ pointerId: number; last: Point } | undefined>(undefined);
  const [view, setView] = useState<LoupeView>(FITTED_VIEW);
  const [dragging, setDragging] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [focusTemporarilyInverted, setFocusTemporarilyInverted] = useState(false);
  const [editingZoom, setEditingZoom] = useState(false);
  const [zoomInput, setZoomInput] = useState("");
  const [hideControlsImmediately, setHideControlsImmediately] = useState(false);
  const [layout, setLayout] = useState({
    stage: { width: 0, height: 0 },
    content: { width: 0, height: 0 },
  });
  const [naturalSize, setNaturalSize] = useState<{ assetId: string; size: DisplayedPreviewSize } | undefined>(undefined);
  const [heifFullSize, setHeifFullSize] = useState<{ assetId: string; size: Size } | undefined>(undefined);
  const [rawPreviewStatus, setRawPreviewStatus] = useState<RawPreviewStatus>({ state: "loadingPreview" });
  const sourceKey = imageSourceKey(active);
  const decodeIdentity = `${sourceKey}:${displaySharpening}:${imageGeneration}`;
  const [heifStatus, setHeifStatus] = useState<HeifDecodeStatus | "probing">("probing");
  // A → B → A can return to the same source after eviction, before B has
  // displayed anything. Only this mount can hide its base or start neighbors.
  const [presentation, setPresentation] = useState({
    key: decodeIdentity, visit: 0, full: false, artifact: false,
  });
  const { visit } = presentation;
  if (presentation.key !== decodeIdentity) {
    setPresentation({ key: decodeIdentity, visit: visit + 1, full: false, artifact: false });
  }
  const handleHeifArtifactDisplayed = useCallback(() => setPresentation(current =>
    current.visit !== visit || current.artifact ? current : { ...current, artifact: true }), [visit]);
  const handleFullReady = useCallback(() => setPresentation(current =>
    current.visit !== visit || current.full ? current : { ...current, full: true }), [visit]);
  const details = useQuery({
    queryKey: assetDetailsQueryKey(active),
    queryFn: () => getAssetDetails(active),
  });
  const heifUsesFullPresentation = active.kind === "heif"
    && renderPlan(active.kind, "loupe").some(
      (step) => step.level === "full" && step.method.type === "heifFull",
    );

  const metadataSize = details.data?.width && details.data.height
    ? { width: details.data.width, height: details.data.height }
    : undefined;
  const currentNaturalSize = naturalSize?.assetId === active.id ? naturalSize.size : undefined;
  const currentHeifSize = heifFullSize?.assetId === active.id ? heifFullSize.size : undefined;
  const rawDisplaySize = active.kind === "raw"
    ? currentNaturalSize?.geometry?.displaySize ?? currentNaturalSize
    : undefined;
  const sourceSize = resolveLoupeSourceSize(
    active.kind,
    currentNaturalSize,
    rawPreviewStatus.state === "fullReady" && rawDisplaySize ? rawDisplaySize : currentHeifSize,
    metadataSize,
    DEFAULT_IMAGE_SIZE,
    currentNaturalSize?.geometry,
  );
  // Interim RAW pixels already establish the visible aspect, even while
  // metadata still supplies the full-resolution scale for the zoom label.
  const displaySize = rawDisplaySize ?? sourceSize;
  // Clamp against the same fractional fit used to draw the photo. Reading
  // offsetWidth here rounds before magnification and can expose a blank edge.
  const stageSize = layout.stage;
  const fittedImageSize = useMemo(() => fitSize(layout.content, displaySize),
    [layout.content, displaySize.width, displaySize.height]);
  const navigatorImageSize = fitSize(NAVIGATOR_MAX_SIZE, displaySize);
  // Focus coordinates describe the camera's frame and the overlay draws in
  // fractions of the content the loupe paints, so the preview has to be the
  // display size with preview padding removed — never the padded raster.
  // `previewGeometry.test.ts` locks that rule down.
  const focusPreviewSize = currentHeifSize
    ?? currentNaturalSize?.geometry?.displaySize
    ?? currentNaturalSize
    ?? metadataSize;
  // `mapFocusRegions` decides whether that preview is the whole frame or an
  // in-camera crop by comparing aspects against the complete image, and
  // `oxy-media` reports that complete size pre-rotation. Match it to the
  // on-screen orientation first, or a portrait frame is mistaken for a
  // cropped preview and its crop can discard every region.
  const focusFullSize = metadataSize && focusPreviewSize
    ? matchDisplayOrientation(metadataSize, focusPreviewSize)
    : metadataSize;
  const mappedFocusRegions = useMemo(
    () => mapFocusRegions(details.data?.focusInfo ?? undefined, focusPreviewSize, focusFullSize),
    [details.data?.focusInfo, focusPreviewSize, focusFullSize],
  );
  const showFocusAreas = focusAreasVisible !== focusTemporarilyInverted;

  // Do not decide which pixel steps fit from the placeholder aspect or a
  // thumbnail alone. Resolve pending input in the first usable layout.
  const scaleReady = fittedImageSize.width > 0 && Boolean(metadataSize || currentHeifSize
    || (active.kind === "heif" && currentNaturalSize?.geometry)
    || (currentNaturalSize && presentation.full));
  const imageBounds = fittedImageSize.width > 0 && (scaleReady || currentNaturalSize) ? fittedImageSize : undefined;
  const centerCycle = (current: LoupeView): LoupeView => {
    // Full pixels can establish the scale before camera metadata arrives.
    // Keep only the focus pending, including through an intervening resize.
    if (!scaleReady || details.isPending) return current.pendingFocus ? current : { ...current, pendingFocus: true };
    const anchor = focusRegionAnchor(mappedFocusRegions);
    return {
      ...current,
      pendingFocus: undefined,
      offset: anchor ? panFromNavigatorPoint(anchor, current.zoom, stageSize, fittedImageSize) : current.offset,
    };
  };
  const applyCycle = (current: LoupeView, steps: number): LoupeView => {
    if (!scaleReady) return current.pendingCycles === steps ? current : { ...current, pendingCycles: steps };
    const maxZoom = zoomForPixelPercent(fittedImageSize, sourceSize, MAX_PIXEL_ZOOM_PERCENT);
    const start = resolveLoupeView(current, stageSize, fittedImageSize, sourceSize);
    const next = nextCycleZoom(start.zoom, fittedImageSize, sourceSize, maxZoom, steps);
    if (next <= 1) return FITTED_VIEW;
    const percent = pixelZoomPercent(fittedImageSize, sourceSize, next);
    return centerCycle(pixelView(FITTED_VIEW, percent, fittedImageSize, sourceSize));
  };
  const frame = currentNaturalSize
    ? { display: displaySize, content: layout.content, full: presentation.full } : undefined;
  const scaledView = view.pendingCycles
    ? applyCycle(view, view.pendingCycles)
    : resolveLoupeView(view, stageSize, imageBounds, scaleReady ? sourceSize : undefined, frame);
  const resolvedView = view.pendingFocus && !view.pendingCycles ? centerCycle(scaledView) : scaledView;
  if (resolvedView !== view) setView(resolvedView);
  const { zoom, offset } = imageBounds ? resolvedView : FITTED_VIEW;

  const waitingForDetail = !presentation.full && Boolean(resolvedView.zoom > 1
    || resolvedView.pendingCycles || resolvedView.pendingPixels || resolvedView.pixels);
  useLayoutEffect(() => {
    if (waitingForDetail) return holdDirectoryWarmup();
  }, [waitingForDetail, visit]);

  useEffect(() => {
    if (activeId !== active.id && restoringActiveId !== activeId) select(active.id);
  }, [active.id, activeId, restoringActiveId, select]);

  const setZoomAroundPoint = useCallback((factor: number, pointFromStageCenter: Point) => {
    const maxZoom = scaleReady ? zoomForPixelPercent(fittedImageSize, sourceSize, MAX_PIXEL_ZOOM_PERCENT) : undefined;
    setView((current) => {
      const previous = current.pendingPixels;
      const percent = previous?.percent ?? current.pixels?.percent;
      let pendingPixels: LoupeView["pendingPixels"];
      let ratio = factor;
      if ((!scaleReady || !presentation.full) && percent !== undefined && percent > 0) {
        // Zoom the available thumbnail now, but keep the gesture in stage
        // pixels, independent of any clamping to the thumbnail's edges.
        const from = previous?.factor ?? 1;
        const to = Math.min(from * factor, MAX_PIXEL_ZOOM_PERCENT / percent);
        if (from === to || to <= 0) return current;
        ratio = to / from;
        const start = previous && current.anchor ? previous.offset : current.offset;
        pendingPixels = { percent, factor: to,
          offset: zoomAtPoint(from, to, start, pointFromStageCenter, stageSize, undefined) };
      }
      const nextZoom = clampZoom(current.zoom * ratio, maxZoom);
      if (nextZoom === current.zoom && !pendingPixels) return current;
      return {
        zoom: nextZoom,
        pendingPixels,
        anchor: pointFromStageCenter,
        preview: nextZoom > 1 && frame && !frame.full ? frame.display : undefined,
        offset: zoomAtPoint(current.zoom, nextZoom, current.offset, pointFromStageCenter, stageSize, imageBounds),
      };
    });
  }, [fittedImageSize, stageSize, sourceSize, scaleReady, imageBounds, frame, presentation.full]);

  const setPixelZoom = (percent: number) => {
    setView(current => {
      const next = pixelView(current, percent, fittedImageSize, sourceSize);
      return { ...next, pendingFocus: undefined, offset: clampPan(next.offset, next.zoom, stageSize, fittedImageSize) };
    });
  };

  const resetZoom = useCallback(() => {
    setView(FITTED_VIEW);
  }, []);

  const cycleZoom = () => setView(current => applyCycle(current, (current.pendingCycles ?? 0) + 1));

  const handleHeifImageSize = useCallback((size: Size) => {
    setHeifFullSize((current) => (
      current?.assetId === active.id
        && current.size.width === size.width
        && current.size.height === size.height
        ? current
        : { assetId: active.id, size }
    ));
  }, [active.id]);

  const handleHeifPreviewStatus = useCallback((status: RawPreviewStatus) => {
    setHeifStatus(status.state === "fullReady"
      ? "complete"
      : status.state === "fullFailed"
        ? "failed"
        : "decoding");
  }, []);

  const handleImageLoad = useCallback((size: DisplayedPreviewSize) => {
    setNaturalSize({ assetId: active.id, size });
  }, [active.id]);

  useEffect(() => {
    if (!settingsOpen) return;
    const closeSettingsOutside = (event: PointerEvent) => {
      const target = event.target;
      if (!(target instanceof Node)) return;
      if (settingsRef.current?.contains(target) || settingsButtonRef.current?.contains(target)) return;
      setSettingsOpen(false);
    };
    document.addEventListener("pointerdown", closeSettingsOutside);
    return () => document.removeEventListener("pointerdown", closeSettingsOutside);
  }, [settingsOpen]);

  const stepSelection = useLoupeStep({ assets, viewport, active, heldIndex, hasNextPage, isFetchingNextPage, fetchNextPage });

  const zoomIn = () => setZoomAroundPoint(1.25, { x: 0, y: 0 });
  const zoomOut = () => setZoomAroundPoint(1 / 1.25, { x: 0, y: 0 });
  useViewerCommands({
    view: "loupe", assets, active, suppressed: keyboardSuppressed || settingsOpen,
    handlers: {
      "loupe.cycleZoom": cycleZoom,
      "loupe.previousAsset": () => stepSelection(-1),
      "loupe.nextAsset": () => stepSelection(1),
      "loupe.zoomIn": zoomIn,
      "loupe.zoomOut": zoomOut,
      "loupe.fit": resetZoom,
      "loupe.actual": () => setPixelZoom(100),
    },
  });

  useEffect(() => {
    const stopInput = listenShortcutInput(event => {
      if ("key" in event && event.key === "Alt" && !event.repeat) setFocusTemporarilyInverted(true);
    });
    const handleKeyUp = (event: KeyboardEvent) => {
      if (event.key === "Alt") setFocusTemporarilyInverted(false);
    };
    const resetTemporaryState = () => setFocusTemporarilyInverted(false);
    window.addEventListener("keyup", handleKeyUp);
    window.addEventListener("blur", resetTemporaryState);
    return () => {
      stopInput();
      window.removeEventListener("keyup", handleKeyUp);
      window.removeEventListener("blur", resetTemporaryState);
    };
  }, []);

  useLayoutEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    const observer = new ResizeObserver(([entry]) => {
      const { width, height } = entry.contentRect;
      const bounds = stage.getBoundingClientRect();
      setLayout({ stage: { width: bounds.width, height: bounds.height }, content: { width, height } });
    });
    observer.observe(stage);
    return () => observer.disconnect();
  }, []);

  const activeIndex = useMemo(() => {
    if (!viewport) return active === assets[0] ? 0 : listedIndex;
    // The dense list may span gaps. Only a matching virtual position can
    // anchor speculative work while the result pages are being replaced.
    const index = viewport.indexOf(active.id);
    if (index === undefined || index < 0) return -1;
    const item = viewport.at(index);
    return item === active || (item && imageSourceKey(item) === sourceKey) ? index : -1;
  }, [active, assets, listedIndex, sourceKey, viewport]);
  const [navigation, setNavigation] = useState({ id: active.id, sourceKey, index: activeIndex, direction: 1 });
  const getAsset = useCallback((index: number) => viewport ? viewport.at(index) : assets[index], [assets, viewport]);
  if (navigation.sourceKey !== sourceKey) {
    // Reset before committing the new renderer. An effect here would run
    // after its cache-hit layout effect and overwrite "complete" with loading.
    const moved = navigation.id !== active.id;
    if (moved) setView(FITTED_VIEW);
    else if (view.preview || view.pendingFocus) {
      setView({ ...view, preview: undefined, anchor: undefined, pendingFocus: undefined });
    }
    setRawPreviewStatus({ state: "loadingPreview" });
    setHeifStatus("probing");
    setNaturalSize(undefined);
    setHeifFullSize(undefined);
    const direction = activeIndex < navigation.index ? -1 : 1;
    setNavigation({ id: active.id, sourceKey, index: activeIndex, direction: moved ? direction : navigation.direction });
  } else if (activeIndex >= 0 && navigation.index !== activeIndex) {
    setNavigation({ ...navigation, index: activeIndex });
  }
  // Rank zero owns the Loupe base and protects its pixels even when a
  // filter removes the current photo from the strip.
  const nearbyPreviewAssets = useMemo(() => activeIndex < 0 ? [active] : [
    active,
    ...[navigation.direction, -navigation.direction, 2 * navigation.direction, -2 * navigation.direction]
      .flatMap((delta) => getAsset(activeIndex + delta) ?? []),
  ], [active, activeIndex, getAsset, navigation.direction]);
  const handleInputZoom = useEffectEvent((factor: number, point: Point) => {
    setZoomAroundPoint(factor, point);
  });
  const handleInputPan = useEffectEvent((delta: Point) => {
    if (dragRef.current) return;
    setView((current) => {
      if (current.zoom <= 1) return current;
      const next = {
        x: current.offset.x + delta.x,
        y: current.offset.y + delta.y,
      };
      // Until the first usable layout, even a horizontal pan could clamp
      // the zoom anchor to the placeholder's vertical edges.
      const offset = imageBounds ? clampPan(next, current.zoom, stageSize, imageBounds) : next;
      if (!current.pendingFocus && offset.x === current.offset.x && offset.y === current.offset.y) return current;
      return { ...current, offset, anchor: undefined, pendingFocus: undefined };
    });
  });
  useEffect(() => {
    const stage = stageRef.current;
    if (!stage) return;
    return listenLoupeInput(
      stage,
      useWorkspaceStore.getState,
      handleInputZoom,
      handleInputPan,
    );
  }, [active.id]);

  const handlePointerDown = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    const overlay = (event.target as HTMLElement)
      .closest(".loupe__controls, .loupe__navigator, .loupe__settings");
    if (zoom <= 1 || event.button !== 0 || overlay) return;
    event.currentTarget.setPointerCapture(event.pointerId);
    setView(cancelPendingFocus);
    dragRef.current = {
      pointerId: event.pointerId,
      start: { x: event.clientX, y: event.clientY },
      offset,
    };
    setDragging(true);
  }, [offset, zoom]);

  const handlePointerMove = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    const drag = dragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    // The drag session follows pointer capture, including macOS three-finger
    // drag where there is no physical button pressure.
    const nextOffset = {
      x: drag.offset.x + event.clientX - drag.start.x,
      y: drag.offset.y + event.clientY - drag.start.y,
    };
    setView((current) => ({
      ...current, anchor: undefined, pendingFocus: undefined,
      offset: clampPan(nextOffset, current.zoom, stageSize, fittedImageSize),
    }));
  }, [stageSize, fittedImageSize]);

  const finishDrag = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    dragRef.current = undefined;
    setDragging(false);
  }, []);

  const dragNavigator = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    const drag = navigatorDragRef.current;
    if (!drag || drag.pointerId !== event.pointerId) return;
    const rect = event.currentTarget.getBoundingClientRect();
    const pointerDelta = {
      x: event.clientX - drag.last.x,
      y: event.clientY - drag.last.y,
    };
    drag.last = { x: event.clientX, y: event.clientY };
    setView((current) => ({
      ...current,
      anchor: undefined,
      pendingFocus: undefined,
      offset: panByNavigatorDelta(
        current.offset,
        pointerDelta,
        current.zoom,
        stageSize,
        fittedImageSize,
        { width: rect.width, height: rect.height },
      ),
    }));
  }, [stageSize, fittedImageSize]);

  const navigatorViewport = useMemo(() => {
    if (!stageSize.width || !fittedImageSize.width) return { left: 0, top: 0, width: 1, height: 1 };
    return getNavigatorViewport(zoom, offset, stageSize, fittedImageSize);
  }, [stageSize, fittedImageSize, offset, zoom]);

  const zoomPercent = scaleReady ? pixelZoomPercent(fittedImageSize, sourceSize, zoom) : undefined;
  const zoomLabel = zoomPercent === undefined ? "—" : `${zoomPercent}%`;
  const beginZoomEdit = () => {
    setZoomInput(zoomPercent === undefined ? "" : String(zoomPercent));
    setEditingZoom(true);
  };
  const commitZoomEdit = () => {
    const percent = Number(zoomInput);
    if (zoomInput.trim() && Number.isFinite(percent)) {
      setPixelZoom(percent);
    }
    setEditingZoom(false);
  };
  const positionLabels: Record<NavigatorPosition, MessageKey> = {
    "top-left": "topLeft",
    "top-right": "topRight",
    "bottom-left": "bottomLeft",
    "bottom-right": "bottomRight",
  };
  let previewStatusText: string | undefined;
  if (active.kind === "raw") {
    previewStatusText = rawPreviewStatus.state === "fullReady"
      ? `${t("rawFullReady")} · ${rawPreviewStatus.width} × ${rawPreviewStatus.height}`
      : t(rawStatusLabels[rawPreviewStatus.state]);
  } else if (active.kind === "heif") {
    previewStatusText = t(heifStatus === "complete" ? "fullQualityReady"
      : heifStatus === "failed" ? "fullQualityFailed" : "fullQualityLoading");
  }

  return (
    <div
      className="loupe"
      ref={loupeRef}
      style={{ "--filmstrip-height": `${filmstripHeight}px` } as React.CSSProperties}
    >
      <div
        className={`loupe__stage ${zoom > 1 ? "is-zoomed" : ""} ${dragging ? "is-dragging" : ""}`}
        ref={stageRef}
        onPointerDown={handlePointerDown}
        onPointerMove={handlePointerMove}
        onPointerUp={finishDrag}
        onPointerCancel={finishDrag}
        onLostPointerCapture={finishDrag}
        onDragStart={(event) => { if (dragRef.current) event.preventDefault(); }}
      >
        <div className="loupe__caption">
          {listedIndex < 0 && heldAsset?.id === active.id ? <small>{heldIndex === undefined ? "保留当前审阅照片 · 不在当前筛选列表中" : t("tagLoupeHeld")}</small> : null}
          {loupeMetadataVisible ? <AssetMetadataBadges asset={active} /> : null}
        </div>
        <div
          className="loupe__image"
          onContextMenu={(event) => onAssetContextMenu(event, active)}
          style={{
            width: fittedImageSize.width || undefined,
            height: fittedImageSize.height || undefined,
            transform: `translate3d(${offset.x}px, ${offset.y}px, 0)`,
          }}
        >
          <div
            className="loupe__render"
            data-asset-id={active.id}
            data-full-ready={isPerfActive() ? presentation.full : undefined}
            style={{
              width: fittedImageSize.width ? fittedImageSize.width * zoom : undefined,
              height: fittedImageSize.height ? fittedImageSize.height * zoom : undefined,
            }}
          >
            {!presentation.artifact ? <Thumbnail
              key={`thumbnail:${sourceKey}:${imageGeneration}`}
              asset={active}
              large
              mirror={navigatorImage}
              onImageLoad={handleImageLoad}
              onFullReady={handleFullReady}
              onRawPreviewStatus={active.kind === "heif"
                ? handleHeifPreviewStatus
                : setRawPreviewStatus}
            /> : null}
            {heifUsesFullPresentation ? (
              <HeifTileCanvas
                key={`heif:${sourceKey}:${imageGeneration}`}
                asset={active}
                displaySharpening={displaySharpening}
                onImageSize={handleHeifImageSize}
                previewDisplaySize={currentNaturalSize?.geometry?.displaySize}
                onArtifactDisplayed={handleHeifArtifactDisplayed}
                onPresentationReady={handleFullReady}
                onStatus={setHeifStatus}
              />
            ) : null}
            <GlobalPersonBoxes key={`global:${active.id}`} asset={active} />
            {showFocusAreas && Boolean(currentNaturalSize || currentHeifSize) && mappedFocusRegions.length > 0 ? (
              <div className="loupe__focus-overlay" aria-hidden="true">
                {mappedFocusRegions.map((region, index) => (
                  <i
                    key={index}
                    className={`loupe__focus-frame ${region.syntheticFrame ? "is-estimated" : ""}`}
                    style={{
                      left: `${region.left * 100}%`,
                      top: `${region.top * 100}%`,
                      width: `${region.width * 100}%`,
                      height: `${region.height * 100}%`,
                    }}
                  />
                ))}
              </div>
            ) : null}
          </div>
        </div>
        {navigatorVisible && zoom > 1.001 ? (
          <div className={`loupe__navigator loupe__navigator--${navigatorPosition}`}>
            <div
              className="loupe__navigator-image"
              style={{
                width: navigatorImageSize.width || undefined,
                height: navigatorImageSize.height || undefined,
              }}
              onPointerDown={(event) => {
                if (event.button !== 0) return;
                event.currentTarget.setPointerCapture(event.pointerId);
                setView(cancelPendingFocus);
                navigatorDragRef.current = {
                  pointerId: event.pointerId,
                  last: { x: event.clientX, y: event.clientY },
                };
              }}
              onPointerMove={dragNavigator}
              onPointerUp={(event) => {
                if (navigatorDragRef.current?.pointerId === event.pointerId) navigatorDragRef.current = undefined;
              }}
              onPointerCancel={() => {
                navigatorDragRef.current = undefined;
              }}
            >
              {presentation.artifact
                ? <Thumbnail key={sourceKey} asset={active} large />
                : <div className="thumbnail thumbnail--large" ref={setNavigatorImage} />}
              <i
                className="loupe__navigator-viewport"
                style={{
                  left: `${navigatorViewport.left * 100}%`,
                  top: `${navigatorViewport.top * 100}%`,
                  width: `${navigatorViewport.width * 100}%`,
                  height: `${navigatorViewport.height * 100}%`,
                }}
              />
            </div>
            <span><LocateFixed size={11} /> {zoomLabel}</span>
          </div>
        ) : null}
        <div
          className={`loupe__controls ${loupeControlsAutoHide ? "is-auto-hidden" : ""} ${hideControlsImmediately ? "is-hide-immediate" : ""} ${settingsOpen ? "is-settings-open" : ""}`}
          onPointerEnter={() => setHideControlsImmediately(false)}
          onPointerLeave={() => setHideControlsImmediately(true)}
        >
          <button onClick={zoomOut} title={t("zoomOut")}>
            <Minus size={14} />
          </button>
          {editingZoom ? (
            <label className="loupe__zoom-input">
              <input
                autoFocus
                inputMode="numeric"
                min={scaleReady ? pixelZoomPercent(fittedImageSize, sourceSize, 1) : 1}
                max={MAX_PIXEL_ZOOM_PERCENT}
                step="1"
                type="number"
                value={zoomInput}
                onBlur={commitZoomEdit}
                onChange={(event) => setZoomInput(event.target.value)}
                onFocus={(event) => event.currentTarget.select()}
                onKeyDown={(event) => {
                  if (event.key === "Enter") event.currentTarget.blur();
                  if (event.key === "Escape") setEditingZoom(false);
                }}
              />
              <span>%</span>
            </label>
          ) : (
            <button className="loupe__zoom-label" onClick={beginZoomEdit} title={t("setZoom")}>
              {zoomLabel}
            </button>
          )}
          <button onClick={zoomIn} title={t("zoomIn")}>
            <Plus size={14} />
          </button>
          <i />
          <button
            aria-keyshortcuts="f"
            aria-pressed={showFocusAreas}
            className={showFocusAreas ? "is-active" : ""}
            onClick={() => runWorkspaceCommand("loupe.toggleFocusAreas")}
            title={`${showFocusAreas ? t("hideFocusAreas") : t("showFocusAreas")} · ${t("focusShortcutHint")}`}
          >
            <Focus size={14} />
          </button>
          <button
            ref={settingsButtonRef}
            className={settingsOpen ? "is-active" : ""}
            onClick={() => setSettingsOpen((open) => !open)}
            title={t("loupeSettings")}
          >
            <Settings2 size={14} />
          </button>
        </div>
        {settingsOpen ? (
          <div className="loupe__settings" ref={settingsRef}>
            <header>
              <span>{t("loupeSettings")}</span>
              <small>{t(loupeWheelZoom ? "directWheelZoomHint" : "wheelZoomHint")}</small>
            </header>
             <button
              aria-pressed={loupeControlsAutoHide}
              className="loupe__settings-toggle"
              onClick={() => setLoupeControlsAutoHide(!loupeControlsAutoHide)}
            >
              <span>{t("autoHideToolbar")}</span>
              <i className={loupeControlsAutoHide ? "is-on" : ""}><b /></i>
            </button>
            <button className="loupe__settings-toggle" onClick={() => runWorkspaceCommand("loupe.toggleNavigator")}>
              <span>{t("showNavigator")}</span>
              <i className={navigatorVisible ? "is-on" : ""}><b /></i>
            </button>
            <span className="loupe__settings-label">{t("navigatorPosition")}</span>
            <div className="loupe__position-grid">
              {positions.map((position) => (
                <button
                  key={position}
                  className={navigatorPosition === position ? "is-active" : ""}
                  onClick={() => setNavigatorPosition(position)}
                  title={t(positionLabels[position])}
                >
                  <span className={`loupe__position-dot loupe__position-dot--${position}`} />
                  {navigatorPosition === position ? <Check size={10} /> : null}
                </button>
              ))}
            </div>
          </div>
        ) : null}
      </div>
      {statusTarget && previewStatusText ? createPortal(
        <span data-preview-state={active.kind === "raw" ? rawPreviewStatus.state : heifStatus} title={previewStatusText}>
          {previewStatusText}
        </span>,
        statusTarget,
      ) : null}
      <FilmstripResize targetRef={loupeRef} t={t} />
      <LoupePredecoder key={JSON.stringify([sessionId, imageGeneration, displaySharpening, navigation.direction])}
        selection={sourceKey} getAsset={getAsset} activeIndex={activeIndex}
        backward={navigation.direction < 0} count={fullPredecodeCount}
        ready={presentation.full} displaySharpening={displaySharpening} />
      <Filmstrip active={active} assets={assets} viewport={viewport} nearbyPreviewAssets={nearbyPreviewAssets} total={total}
        fetchNextPage={fetchNextPage} hasNextPage={hasNextPage} isFetchingNextPage={isFetchingNextPage}
        onAssetContextMenu={onAssetContextMenu} onAssetDrag={onAssetDrag} />
    </div>
  );
}
