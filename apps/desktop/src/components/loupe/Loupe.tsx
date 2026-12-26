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
import { useMarkingShortcuts } from "@/lib/hooks/useMarkingShortcuts";
import { getAssetDetails } from "@/lib/api";
import { focusRegionAnchor, mapFocusRegions } from "@/lib/ui/focusArea";
import type { MessageKey } from "@/lib/i18n";
import type { RawPreviewStatus } from "@/lib/media/rawPreview";
import { renderPlan } from "@/lib/preview/preview";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary, HeifDecodeStatus, NavigatorPosition } from "@/types";
import { AssetMetadataBadges } from "@/components/common/AssetMetadataBadges";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import { Filmstrip } from "@/components/browsing/Filmstrip";
import { useImageProjectionStore } from "@/lib/projection/imageProjection";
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

function elementSize(element: HTMLElement | null): Size {
  return {
    width: element?.offsetWidth ?? 0,
    height: element?.offsetHeight ?? 0,
  };
}

function elementContentSize(element: HTMLElement): Size {
  const style = window.getComputedStyle(element);
  return {
    width: Math.max(0, element.clientWidth - parseFloat(style.paddingLeft) - parseFloat(style.paddingRight)),
    height: Math.max(0, element.clientHeight - parseFloat(style.paddingTop) - parseFloat(style.paddingBottom)),
  };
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
  const active = props.assets.find(asset => asset.id === activeId)
    ?? (props.heldAsset?.id === activeId ? props.heldAsset : undefined) ?? props.assets[0];
  if (!active) return null;
  if (active.kind !== "video") return <PhotoLoupe {...props} />;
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
}: LoupeProps) {
  const imageGeneration = useImageProjectionStore((state) => state.generation);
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
  const setNavigatorVisible = useWorkspaceStore((state) => state.setNavigatorVisible);
  const setNavigatorPosition = useWorkspaceStore((state) => state.setNavigatorPosition);
  const setFocusAreasVisible = useWorkspaceStore((state) => state.setFocusAreasVisible);
  const setLoupeControlsAutoHide = useWorkspaceStore((state) => state.setLoupeControlsAutoHide);
  const shortcuts = useWorkspaceStore((state) => state.shortcuts);
  const listedActive = assets.find((asset) => asset.id === activeId);
  const active = listedActive ?? (heldAsset?.id === activeId ? heldAsset : undefined) ?? assets[0];
  const stageRef = useRef<HTMLDivElement>(null);
  const imageRef = useRef<HTMLDivElement>(null);
  const navigatorRef = useRef<HTMLDivElement>(null);
  const settingsRef = useRef<HTMLDivElement>(null);
  const settingsButtonRef = useRef<HTMLButtonElement>(null);
  const loupeRef = useRef<HTMLDivElement>(null);
  const dragRef = useRef<{ pointerId: number; start: Point; offset: Point } | undefined>(undefined);
  const navigatorDragRef = useRef<{ pointerId: number; last: Point } | undefined>(undefined);
  const [{ zoom, offset }, setView] = useState(FITTED_VIEW);
  const [dragging, setDragging] = useState(false);
  const [settingsOpen, setSettingsOpen] = useState(false);
  const [focusTemporarilyInverted, setFocusTemporarilyInverted] = useState(false);
  const [editingZoom, setEditingZoom] = useState(false);
  const [zoomInput, setZoomInput] = useState("");
  const [hideControlsImmediately, setHideControlsImmediately] = useState(false);
  const [layoutVersion, setLayoutVersion] = useState(0);
  const [stageContentSize, setStageContentSize] = useState<Size>({ width: 0, height: 0 });
  const [naturalSize, setNaturalSize] = useState<{ assetId: string; size: DisplayedPreviewSize } | undefined>(undefined);
  const [heifFullSize, setHeifFullSize] = useState<{ assetId: string; size: Size } | undefined>(undefined);
  const [rawPreviewStatus, setRawPreviewStatus] = useState<RawPreviewStatus>({ state: "loadingPreview" });
  const [displayedHeifArtifact, setDisplayedHeifArtifact] = useState<string>();
  const heifPresentationIdentity = `${active.id}:${active.modifiedAtMs}:${displaySharpening}:${imageGeneration}`;
  const handleHeifArtifactDisplayed = useCallback(() => setDisplayedHeifArtifact(heifPresentationIdentity), [heifPresentationIdentity]);
  const [heifStatus, setHeifStatus] = useState<HeifDecodeStatus | "probing">("probing");
  const decodeIdentity = `${active.id}:${active.modifiedAtMs}:${displaySharpening}:${imageGeneration}`;
  const [fullyDecoded, setFullyDecoded] = useState<string>();
  const handleFullReady = useCallback(() => setFullyDecoded(decodeIdentity), [decodeIdentity]);
  const details = useQuery({
    queryKey: ["asset-details", active.id],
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
  const fittedImageSize = fitSize(stageContentSize, displaySize);
  const navigatorImageSize = fitSize(NAVIGATOR_MAX_SIZE, displaySize);
  // Focus coordinates describe the camera's frame and the overlay draws in
  // fractions of the content the loupe paints, so the preview has to be the
  // display size with preview padding removed — never the padded raster.
  // `previewGeometry.test.ts` locks that rule down.
  const focusPreviewSize = currentNaturalSize?.geometry?.displaySize
    ?? currentHeifSize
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

  useEffect(() => {
    if (activeId !== active.id && restoringActiveId !== activeId) select(active.id);
  }, [active.id, activeId, restoringActiveId, select]);

  const getSizes = useCallback(() => ({
    stage: elementSize(stageRef.current),
    image: elementSize(imageRef.current),
  }), []);

  const setZoomAroundPoint = useCallback((next: number | ((current: number) => number), pointFromStageCenter: Point) => {
    const maxZoom = zoomForPixelPercent(fittedImageSize, sourceSize, MAX_PIXEL_ZOOM_PERCENT);
    const { stage, image } = getSizes();
    setView((current) => {
      const nextZoom = clampZoom(typeof next === "number" ? next : next(current.zoom), maxZoom);
      if (nextZoom === current.zoom) return current;
      return {
        zoom: nextZoom,
        offset: zoomAtPoint(current.zoom, nextZoom, current.offset, pointFromStageCenter, stage, image),
      };
    });
  }, [fittedImageSize, getSizes, sourceSize]);

  const resetZoom = useCallback(() => {
    setView(FITTED_VIEW);
  }, []);

  const cycleZoom = useCallback(() => {
    const maxZoom = zoomForPixelPercent(fittedImageSize, sourceSize, MAX_PIXEL_ZOOM_PERCENT);
    const nextZoom = nextCycleZoom(zoom, fittedImageSize, sourceSize, maxZoom);
    if (nextZoom <= 1) {
      resetZoom();
      return;
    }
    // Center the zoom on the shooting focus area when one was parsed;
    // otherwise fall back to the image center.
    const anchor = focusRegionAnchor(mappedFocusRegions) ?? { x: 0.5, y: 0.5 };
    const { stage, image } = getSizes();
    setView({ zoom: nextZoom, offset: panFromNavigatorPoint(anchor, nextZoom, stage, image) });
  }, [fittedImageSize, getSizes, mappedFocusRegions, resetZoom, sourceSize, zoom]);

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

  useMarkingShortcuts(assets, keyboardSuppressed, active);

  useEffect(() => {
    const editableTarget = (target: EventTarget | null) => (
      target instanceof Element
      && Boolean(target.closest("input, textarea, select, [contenteditable='true'], [role='dialog'], [role='menu']"))
    );
    const stopInput = listenShortcutInput((event) => {
      if ("key" in event && event.key === "Alt") {
        if (!event.repeat) setFocusTemporarilyInverted(true);
        return;
      }
      if ("key" in event && event.isComposing) return;
      if (keyboardSuppressed) return;
      if (useWorkspaceStore.getState().settingsOpen || editableTarget(event.target)) return;
      if (matchesAction(event, shortcuts, "loupe.toggleFocusAreas")) {
        if ("key" in event && event.repeat) return;
        event.preventDefault();
        setFocusAreasVisible(!focusAreasVisible);
        return;
      }
      if (matchesAction(event, shortcuts, "loupe.cycleZoom")) {
        if ("key" in event && event.repeat) return;
        event.preventDefault();
        cycleZoom();
        return;
      }
      if (matchesAction(event, shortcuts, "loupe.previousAsset")) {
        event.preventDefault();
        stepSelection(-1);
        return;
      }
      if (matchesAction(event, shortcuts, "loupe.nextAsset")) {
        event.preventDefault();
        stepSelection(1);
      }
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
  }, [cycleZoom, focusAreasVisible, keyboardSuppressed, setFocusAreasVisible, shortcuts, stepSelection]);

  useLayoutEffect(() => {
    const stage = stageRef.current;
    const image = imageRef.current;
    if (!stage || !image) return;
    const observer = new ResizeObserver(() => {
      const sizes = getSizes();
      const contentSize = elementContentSize(stage);
      setStageContentSize((current) => (
        current.width === contentSize.width && current.height === contentSize.height
          ? current
          : contentSize
      ));
      setView((current) => ({
        ...current,
        offset: clampPan(current.offset, current.zoom, sizes.stage, sizes.image),
      }));
      setLayoutVersion((version) => version + 1);
    });
    observer.observe(stage);
    observer.observe(image);
    return () => observer.disconnect();
  }, [getSizes]);

  const activeIndex = viewport?.indexOf(active.id) ?? assets.indexOf(active);
  const [navigation, setNavigation] = useState({ id: active.id, index: activeIndex, direction: 1 });
  const getAsset = useCallback((index: number) => viewport ? viewport.at(index) : assets[index], [assets, viewport]);
  if (navigation.id !== active.id) {
    // Reset before committing the new renderer. An effect here would run
    // after its cache-hit layout effect and overwrite "complete" with loading.
    setView(FITTED_VIEW);
    setRawPreviewStatus({ state: "loadingPreview" });
    setHeifStatus("probing");
    setNaturalSize(undefined);
    setHeifFullSize(undefined);
    setNavigation({ id: active.id, index: activeIndex, direction: activeIndex < navigation.index ? -1 : 1 });
  }
  const nearbyPreviewAssets = useMemo(() => (
    [0, navigation.direction, -navigation.direction, 2 * navigation.direction, -2 * navigation.direction]
      .flatMap((delta) => getAsset(activeIndex + delta) ?? [])
  ), [activeIndex, getAsset, navigation.direction]);
  const predecodeAssets = useMemo(() => activeIndex < 0 ? [] : (
    Array.from({ length: fullPredecodeCount }, (_, index) => getAsset(activeIndex + (index + 1) * navigation.direction))
      .filter((asset): asset is AssetSummary => asset !== undefined && asset.kind !== "video")
  ), [activeIndex, getAsset, fullPredecodeCount, navigation.direction]);
  const handleInputZoom = useEffectEvent((factor: number, point: Point) => {
    setZoomAroundPoint((current) => current * factor, point);
  });
  const handleInputPan = useEffectEvent((delta: Point) => {
    if (dragRef.current) return;
    const { stage, image } = getSizes();
    setView((current) => {
      if (current.zoom <= 1) return current;
      const offset = clampPan({
        x: current.offset.x + delta.x,
        y: current.offset.y + delta.y,
      }, current.zoom, stage, image);
      if (offset.x === current.offset.x && offset.y === current.offset.y) return current;
      return { ...current, offset };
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
    const { stage, image } = getSizes();
    const nextOffset = {
      x: drag.offset.x + event.clientX - drag.start.x,
      y: drag.offset.y + event.clientY - drag.start.y,
    };
    setView((current) => ({ ...current, offset: clampPan(nextOffset, current.zoom, stage, image) }));
  }, [getSizes]);

  const finishDrag = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    if (dragRef.current?.pointerId !== event.pointerId) return;
    dragRef.current = undefined;
    setDragging(false);
  }, []);

  const dragNavigator = useCallback((event: React.PointerEvent<HTMLDivElement>) => {
    const drag = navigatorDragRef.current;
    const rect = navigatorRef.current?.getBoundingClientRect();
    if (!drag || drag.pointerId !== event.pointerId || !rect) return;
    const pointerDelta = {
      x: event.clientX - drag.last.x,
      y: event.clientY - drag.last.y,
    };
    drag.last = { x: event.clientX, y: event.clientY };
    const { stage, image } = getSizes();
    setView((current) => ({
      ...current,
      offset: panByNavigatorDelta(
        current.offset,
        pointerDelta,
        current.zoom,
        stage,
        image,
        { width: rect.width, height: rect.height },
      ),
    }));
  }, [getSizes]);

  const navigatorViewport = useMemo(() => {
    const { stage, image } = getSizes();
    if (!stage.width || !image.width) return { left: 0, top: 0, width: 1, height: 1 };
    return getNavigatorViewport(zoom, offset, stage, image);
  }, [getSizes, layoutVersion, offset, zoom]);

  const zoomLabel = `${pixelZoomPercent(fittedImageSize, sourceSize, zoom)}%`;
  const beginZoomEdit = () => {
    setZoomInput(String(pixelZoomPercent(fittedImageSize, sourceSize, zoom)));
    setEditingZoom(true);
  };
  const commitZoomEdit = () => {
    const percent = Number(zoomInput);
    if (zoomInput.trim() && Number.isFinite(percent)) {
      setZoomAroundPoint(
        zoomForPixelPercent(fittedImageSize, sourceSize, percent),
        { x: 0, y: 0 },
      );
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
          {!listedActive && heldAsset?.id === active.id ? <small>{heldIndex === undefined ? "保留当前审阅照片 · 不在当前筛选列表中" : t("tagLoupeHeld")}</small> : null}
          {loupeMetadataVisible ? <AssetMetadataBadges asset={active} /> : null}
        </div>
        <div
          className="loupe__image"
          onContextMenu={(event) => onAssetContextMenu(event, active)}
          ref={imageRef}
          style={{
            width: fittedImageSize.width || undefined,
            height: fittedImageSize.height || undefined,
            transform: `translate3d(${offset.x}px, ${offset.y}px, 0)`,
          }}
        >
          <div
            className="loupe__render"
            data-asset-id={active.id}
            style={{
              width: fittedImageSize.width ? fittedImageSize.width * zoom : undefined,
              height: fittedImageSize.height ? fittedImageSize.height * zoom : undefined,
            }}
          >
            {displayedHeifArtifact !== heifPresentationIdentity ? <Thumbnail
              key={`thumbnail:${active.id}:${imageGeneration}`}
              asset={active}
              large
              onImageLoad={handleImageLoad}
              onFullReady={handleFullReady}
              onRawPreviewStatus={active.kind === "heif"
                ? handleHeifPreviewStatus
                : setRawPreviewStatus}
            /> : null}
            {heifUsesFullPresentation ? (
              <HeifTileCanvas
                key={`heif:${active.id}:${imageGeneration}`}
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
              ref={navigatorRef}
              style={{
                width: navigatorImageSize.width || undefined,
                height: navigatorImageSize.height || undefined,
              }}
              onPointerDown={(event) => {
                if (event.button !== 0) return;
                event.currentTarget.setPointerCapture(event.pointerId);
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
              <Thumbnail asset={active} large />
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
          <button onClick={() => setZoomAroundPoint(zoom / 1.25, { x: 0, y: 0 })} title={t("zoomOut")}>
            <Minus size={14} />
          </button>
          {editingZoom ? (
            <label className="loupe__zoom-input">
              <input
                autoFocus
                inputMode="numeric"
                min={pixelZoomPercent(fittedImageSize, sourceSize, 1)}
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
          <button onClick={() => setZoomAroundPoint(zoom * 1.25, { x: 0, y: 0 })} title={t("zoomIn")}>
            <Plus size={14} />
          </button>
          <i />
          <button
            aria-keyshortcuts="f"
            aria-pressed={showFocusAreas}
            className={showFocusAreas ? "is-active" : ""}
            onClick={() => setFocusAreasVisible(!focusAreasVisible)}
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
            <button className="loupe__settings-toggle" onClick={() => setNavigatorVisible(!navigatorVisible)}>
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
      <LoupePredecoder key={decodeIdentity} assets={predecodeAssets} ready={fullyDecoded === decodeIdentity} displaySharpening={displaySharpening} />
      <Filmstrip active={active} assets={assets} viewport={viewport} nearbyPreviewAssets={nearbyPreviewAssets} total={total}
        fetchNextPage={fetchNextPage} hasNextPage={hasNextPage} isFetchingNextPage={isFetchingNextPage}
        onAssetContextMenu={onAssetContextMenu} onAssetDrag={onAssetDrag} />
    </div>
  );
}
