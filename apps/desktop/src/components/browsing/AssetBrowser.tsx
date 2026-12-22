import { useVirtualizer } from "@tanstack/react-virtual";
import { FileImage, Folder } from "lucide-react";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import {
  activeAssetIndex,
  gridRowCount,
  gridRowForAsset,
  virtualAssetCount,
} from "@/lib/assets/assetViewPosition";
import { requestMetadata, startAssetDrag } from "@/lib/api";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import { useAssetDrag } from "@/lib/hooks/useAssetDrag";
import type { MessageKey } from "@/lib/i18n";
import { useExternalAppSettings } from "@/lib/media/externalApps";
import { AssetContextMenu, type AssetMenuTarget, type FolderMenuTarget } from "./AssetContextMenu";
import { acceptMetadataProjections } from "@/lib/projection/metadataProjection";
import { matchesAction } from "@/lib/ui/shortcuts";
import { listenShortcutInput } from "@/lib/ui/shortcutInput";
import { useMarkingShortcuts } from "@/lib/hooks/useMarkingShortcuts";
import {
  backgroundPreviewIntents,
  PreviewScheduleScope,
  viewportPreviewIntents,
} from "@/lib/preview/previewScheduling";
import { useOrientationRetention } from "@/lib/hooks/useOrientationRetention";
import { useWorkspaceStore } from "@/store";
import { burstAdjustedTotal, useBurstGroups } from "@/lib/browse/burstGroups";
import { folderName } from "@/lib/browse/folderImport";
import { parentFolderPath, relativeFolderPath } from "@/lib/browse/folderPaths";
import type { AssetSummary, BurstGroup, FileDeletionMode, TagBrowseFolder, ViewMode } from "@/types";
import { AssetMetadataBadges } from "@/components/common/AssetMetadataBadges";
import { Loupe } from "@/components/loupe/Loupe";
import { Thumbnail } from "./Thumbnail";

export interface GridPosition {
  scrollTop: number;
  focus?: string;
}

const NO_FOLDERS: TagBrowseFolder[] = [];

interface AssetBrowserProps {
  sessionId?: string;
  searchBasePath?: string;
  folders?: TagBrowseFolder[];
  onOpenFolder?: (folder: TagBrowseFolder) => void;
  onLocateInBrowse?: (target: AssetSummary | TagBrowseFolder) => void;
  locatedPhoto?: Pick<AssetSummary, "id" | "path">;
  photoCount?: number;
  gridPosition?: GridPosition;
  heldIndex?: number;
  assets: AssetSummary[];
  viewport?: ViewportAssets;
  heldAsset?: AssetSummary;
  loupeStatusTarget?: HTMLElement | null;
  restoringActiveId?: string;
  total: number;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  fetchNextPage: () => void;
  onTrashAssets: (assets: AssetSummary[]) => void;
  onCopyAssetPath: (asset: AssetSummary, relative: boolean) => void;
  onOpenInFileManager: (path: string) => void;
  onOpenExternal: (path: string, appId?: string) => void;
  deletionMode: FileDeletionMode;
  view: ViewMode;
  t: (key: MessageKey) => string;
}

interface AssetCardProps {
  asset: AssetSummary;
  searchBasePath?: string;
  resourcesEnabled: boolean;
  priority: "nearby" | "visible";
  rank: number;
  selected: boolean;
  focused: boolean;
  onSelect: (id: string, additive: boolean, range: boolean) => void;
  onContextMenu: (event: React.MouseEvent, asset: AssetSummary) => void;
  onOpen: (id: string) => void;
  onFocusAsset?: (id: string) => void;
  onAssetDrag: (asset: AssetSummary) => void;
  showMetadata: boolean;
  /** Burst this tile belongs to; collapsed groups expose only their first frame. */
  burst?: BurstGroup;
  burstExpanded?: boolean;
  burstMemberIndex?: number;
  expandBurstLabel: string;
  collapseBurstLabel: string;
  collapseBurstText: string;
  onToggleBurst?: (representative: string) => void;
}

function sourceFolder(base: string, path: string) {
  const relative = relativeFolderPath(base, parentFolderPath(path));
  return relative === "." ? folderName(base) || base : relative;
}

const AssetCard = memo(function AssetCard({
  asset,
  searchBasePath,
  resourcesEnabled,
  priority,
  rank,
  selected,
  focused,
  onSelect,
  onContextMenu,
  onOpen,
  onFocusAsset,
  onAssetDrag,
  showMetadata,
  burst,
  burstExpanded = false,
  burstMemberIndex,
  expandBurstLabel,
  collapseBurstLabel,
  collapseBurstText,
  onToggleBurst,
}: AssetCardProps) {
  const drag = useAssetDrag(asset, onAssetDrag);
  const expandedFromCollapsedAtRef = useRef(Number.NEGATIVE_INFINITY);
  const handleContextMenu = useCallback((event: React.MouseEvent) => {
    onContextMenu(event, asset);
  }, [onContextMenu, asset]);
  const handleBurstToggle = useCallback((event: React.MouseEvent) => {
    event.stopPropagation();
    if (burst) onToggleBurst?.(burst.representative);
  }, [burst, onToggleBurst]);
  const handleSelect = useCallback((event: React.MouseEvent) => {
    if (burst && !burstExpanded) {
      expandedFromCollapsedAtRef.current = event.timeStamp;
      onToggleBurst?.(burst.representative);
    }
    onSelect(asset.id, event.metaKey || event.ctrlKey, event.shiftKey);
  }, [asset.id, burst, burstExpanded, onSelect, onToggleBurst]);
  const handleOpen = useCallback((event: React.MouseEvent) => {
    const expandedDuringThisDoubleClick = event.timeStamp - expandedFromCollapsedAtRef.current < 500;
    if (burst && (!burstExpanded || expandedDuringThisDoubleClick)) return;
    onOpen(asset.id);
  }, [asset.id, burst, burstExpanded, onOpen]);
  const burstClassName = burstExpanded
    ? ` is-burst-expanded${burstMemberIndex === 0 ? " is-burst-first" : ""}${
      burstMemberIndex === (burst?.members.length ?? 0) - 1 ? " is-burst-last" : ""
    }`
    : "";
  return (
    <button
      {...drag}
      data-grid-key={asset.id}
      className={`asset-card${selected ? " is-selected" : ""}${focused ? " is-active" : ""}${burstClassName}`}
      onFocus={onFocusAsset ? () => onFocusAsset(asset.id) : undefined}
      onClick={handleSelect}
      onDoubleClick={handleOpen}
      onContextMenu={handleContextMenu}
      title={asset.path}
    >
      <Thumbnail
        asset={asset}
        enabled={resourcesEnabled}
        priority={priority}
        rank={rank}
      />
      {burst ? (
        <span
          className={`asset-card__burst ${burstExpanded ? "is-expanded" : ""}`}
          onClick={handleBurstToggle}
          title={burstExpanded ? collapseBurstLabel : expandBurstLabel}
          aria-label={burstExpanded ? collapseBurstLabel : expandBurstLabel}
        >
          {burstExpanded ? collapseBurstText : `×${burst.members.length}`}
        </span>
      ) : null}
      <span className="asset-card__name">{asset.name}</span>
      <span className="asset-card__meta">
        {searchBasePath ? (
          <span className="asset-card__source"><bdi>{sourceFolder(searchBasePath, asset.path)}</bdi></span>
        ) : asset.extension}
        {showMetadata ? <AssetMetadataBadges asset={asset} /> : null}
        {asset.hasSidecar ? <i title="XMP sidecar" /> : null}
      </span>
    </button>
  );
});

export function AssetBrowser(props: AssetBrowserProps) {
  const [contextMenu, setContextMenu] = useState<AssetMenuTarget | FolderMenuTarget>();
  const [dragError, setDragError] = useState<string>();
  const onAssetDrag = useCallback((asset: AssetSummary) => {
    const state = useWorkspaceStore.getState();
    const selected = new Set(state.selectedIds);
    const targets = props.view === "grid" && selected.has(asset.id)
      ? props.assets.filter((candidate) => selected.has(candidate.id))
      : [asset];
    if (!selected.has(asset.id)) state.select(asset.id);
    setDragError(undefined);
    if (targets.some(item => item.kind === "video")) { setDragError(props.t("videoReadOnly")); return; }
    void startAssetDrag(targets.map((target) => target.path), asset.path)
      .catch((error: unknown) => setDragError(String(error)));
  }, [props.assets, props.view, props.t]);
  const externalApps = useExternalAppSettings();
  const openSettings = useWorkspaceStore((state) => state.openSettings);
  const select = useWorkspaceStore((state) => state.select);
  const dismissContextMenu = useCallback(() => setContextMenu(undefined), []);
  const showContextMenu = useCallback((event: React.MouseEvent, asset: AssetSummary) => {
    event.preventDefault();
    event.stopPropagation();
    if (!useWorkspaceStore.getState().selectedIds.includes(asset.id)) select(asset.id);
    setContextMenu({
      asset,
      x: event.clientX,
      y: event.clientY,
    });
  }, [select]);
  const showFolderContextMenu = useCallback((event: React.MouseEvent, folder: TagBrowseFolder) => {
    event.preventDefault();
    event.stopPropagation();
    setContextMenu({ folder, x: event.clientX, y: event.clientY });
  }, []);
  const requestTrash = useCallback((asset: AssetSummary) => {
    const selected = new Set(useWorkspaceStore.getState().selectedIds);
    const targets = selected.has(asset.id)
      ? props.assets.filter((candidate) => selected.has(candidate.id))
      : [asset];
    if (targets.some(item => item.kind === "video") || asset.kind === "video") {
      setDragError(props.t("videoReadOnly")); return;
    }
    props.onTrashAssets(targets.length ? targets : [asset]);
  }, [props.assets, props.onTrashAssets, props.t]);

  let content;
  if (props.assets.length === 0 && !props.folders?.length && !(props.view === "loupe" && props.heldAsset)) {
    content = (
      <div className="no-results">
        <FileImage size={31} strokeWidth={1.25} />
        <strong>{props.t("noResults")}</strong>
        <span>{props.t("noResultsBody")}</span>
      </div>
    );
  } else if (props.view === "loupe") {
    content = (
      <Loupe
        sessionId={props.sessionId}
        assets={props.assets}
        viewport={props.viewport}
        heldAsset={props.heldAsset}
        heldIndex={props.heldIndex}
        statusTarget={props.loupeStatusTarget}
        restoringActiveId={props.restoringActiveId}
        total={props.photoCount ?? props.total}
        fetchNextPage={props.fetchNextPage}
        hasNextPage={props.hasNextPage}
        isFetchingNextPage={props.isFetchingNextPage}
        keyboardSuppressed={Boolean(contextMenu)}
        onAssetContextMenu={showContextMenu}
        onAssetDrag={onAssetDrag}
        t={props.t}
      />
    );
  } else {
    content = (
      <div className="asset-browser-grid">
        <VirtualGrid
          {...props}
          keyboardSuppressed={Boolean(contextMenu)}
          onAssetContextMenu={showContextMenu}
          onFolderContextMenu={props.onLocateInBrowse ? showFolderContextMenu : undefined}
          onAssetDrag={onAssetDrag}
        />
        {props.isFetchingNextPage ? <div className="loading-more" role="status">Loading...</div> : null}
      </div>
    );
  }

  return (
    <>
      {dragError ? <div className="search-query-error" role="alert">
        {props.t("assetDragFailed")}: {dragError}
        <button onClick={() => setDragError(undefined)}>{props.t("dismissNotice")}</button>
      </div> : null}
      {content}
      {contextMenu && "folder" in contextMenu && props.onLocateInBrowse ? <AssetContextMenu
        key={`${contextMenu.folder.path}:${contextMenu.x}:${contextMenu.y}`}
        mode="folder"
        target={contextMenu}
        t={props.t}
        onDismiss={dismissContextMenu}
        onLocateInBrowse={props.onLocateInBrowse}
      /> : null}
      {contextMenu && "asset" in contextMenu ? <AssetContextMenu
        key={`${contextMenu.asset.id}:${contextMenu.x}:${contextMenu.y}`}
        target={contextMenu}
        settings={externalApps.data}
        settingsError={externalApps.isError}
        deletionMode={props.deletionMode}
        t={props.t}
        onDismiss={dismissContextMenu}
        onOpen={props.onOpenExternal}
        onSettings={() => openSettings("externalApps")}
        onCopy={props.onCopyAssetPath}
        onReveal={props.onOpenInFileManager}
        locateLabel={props.searchBasePath ? props.t("browseContainingFolder") : undefined}
        onLocateInBrowse={props.onLocateInBrowse}
        selectionCount={useWorkspaceStore.getState().selectedIds.length}
        readOnly={props.assets.some(asset => asset.kind === "video" && useWorkspaceStore.getState().selectedIds.includes(asset.id))}
        onTrash={requestTrash}
      /> : null}

    </>
  );
}

function VirtualGrid({
  assets,
  viewport,
  searchBasePath,
  folders = NO_FOLDERS,
  onOpenFolder,
  locatedPhoto,
  gridPosition,
  total,
  hasNextPage,
  isFetchingNextPage,
  fetchNextPage,
  t,
  keyboardSuppressed = false,
  onAssetContextMenu,
  onFolderContextMenu,
  onAssetDrag,
}: AssetBrowserProps & {
  keyboardSuppressed?: boolean;
  onAssetContextMenu: (event: React.MouseEvent, asset: AssetSummary) => void;
  onFolderContextMenu?: (event: React.MouseEvent, folder: TagBrowseFolder) => void;
  onAssetDrag: (asset: AssetSummary) => void;
}) {
  const parentRef = useRef<HTMLDivElement>(null);
  const [width, setWidth] = useState(900);
  const [folderFocus, setFolderFocus] = useState<string>();
  const activeId = useWorkspaceStore((state) => state.activeId);
  const selectedIds = useWorkspaceStore((state) => state.selectedIds);
  const select = useWorkspaceStore((state) => state.select);
  const selectRange = useWorkspaceStore((state) => state.selectRange);
  const setView = useWorkspaceStore((state) => state.setView);
  const shortcuts = useWorkspaceStore((state) => state.shortcuts);
  const openAsset = useCallback((id: string) => {
    if (gridPosition) gridPosition.focus = id;
    select(id);
    setView("loupe");
  }, [gridPosition, select, setView]);
  const thumbnailOrientation = useWorkspaceStore((state) => state.thumbnailOrientation);
  const burstGroupingEnabled = useWorkspaceStore((state) => state.burstGroupingEnabled);
  const gridMetadataVisible = useWorkspaceStore((state) => state.gridMetadataVisible);
  // Bursts collapse in the grid only: the loupe keeps every frame, which is
  // the whole point of shooting a burst.
  const { visible: gridAssets, byMember, expanded, toggle } = useBurstGroups(
    assets,
    burstGroupingEnabled && !onOpenFolder,
  );
  const gridAssetIds = useMemo(() => gridAssets.map((asset) => asset.id), [gridAssets]);
  const handleSelect = useCallback((id: string, additive: boolean, range: boolean) => {
    setFolderFocus(undefined);
    if (gridPosition) gridPosition.focus = id;
    if (range && viewport) viewport.range(id, additive);
    else if (range) selectRange(gridAssetIds, id, additive);
    else select(id, additive);
  }, [gridAssetIds, gridPosition, select, selectRange, viewport]);
  const focusPhoto = useCallback((id: string) => {
    setFolderFocus(undefined);
    if (gridPosition) gridPosition.focus = id;
  }, [gridPosition]);
  const getAsset = useCallback((index: number) => viewport ? viewport.at(index) : gridAssets[index], [viewport, gridAssets]);
  const findAsset = useCallback((id?: string) => viewport ? viewport.indexOf(id) : activeAssetIndex(gridAssets, id), [viewport, gridAssets]);
  const usesPortraitThumbnails = thumbnailOrientation === "portrait";
  const rowHeight = usesPortraitThumbnails ? 274 : 194;
  const columns = Math.max(2, Math.floor(width / (usesPortraitThumbnails ? 150 : 190)));
  const adjustedTotal = burstAdjustedTotal(total, assets.length, gridAssets.length);
  const loadedCount = gridAssets.length + folders.length;
  const assetCount = virtualAssetCount(loadedCount, adjustedTotal);
  const rowCount = gridRowCount(assetCount, columns);
  const loadedRowCount = gridRowCount(loadedCount, columns);
  const restoreActiveId = useRef(locatedPhoto ? undefined : activeId).current;
  const restoreAssetIndex = findAsset(restoreActiveId);
  const restoreRowIndex = restoreAssetIndex === undefined
    ? undefined
    : gridRowForAsset(restoreAssetIndex + folders.length, columns);
  const locatedIndex = findAsset(locatedPhoto?.id);
  const locatedRow = locatedIndex === undefined ? undefined : gridRowForAsset(locatedIndex + folders.length, columns);
  const locatedGroup = locatedPhoto && byMember.get(locatedPhoto.path)?.representative;
  const collapsedLocatedGroup = locatedGroup && locatedGroup !== locatedPhoto?.path && !expanded.has(locatedGroup)
    ? locatedGroup : undefined;
  const restoreApplied = useRef(false);
  const pagingByViewport = Boolean(viewport);
  const virtualizer = useVirtualizer({
    count: rowCount,
    initialOffset: gridPosition?.scrollTop ?? 0,
    getScrollElement: () => parentRef.current,
    estimateSize: () => rowHeight,
    overscan: 6,
  });
  const rows = virtualizer.getVirtualItems();
  const restoreScroll = useRef(gridPosition?.scrollTop ?? 0);
  const restoreFocus = useRef(locatedPhoto?.id ?? gridPosition?.focus);
  const positionApplied = useRef(false);
  useLayoutEffect(() => {
    const element = parentRef.current;
    if (!gridPosition || !element || positionApplied.current) return;
    element.scrollTop = restoreScroll.current;
    if (!pagingByViewport && element.scrollTop < restoreScroll.current && hasNextPage) return;
    positionApplied.current = true;
  }, [gridPosition, hasNextPage, assetCount, pagingByViewport]);
  const collapsingRepresentativeRef = useRef<string | undefined>(undefined);
  const toggleBurst = useCallback((representative: string) => {
    if (expanded.has(representative)) {
      collapsingRepresentativeRef.current = representative;
      const representativeAsset = assets.find((asset) => asset.path === representative);
      if (representativeAsset) select(representativeAsset.id);
    }
    toggle(representative);
  }, [assets, expanded, select, toggle]);
  const resourcesEnabled = true;
  const viewportCenter = (parentRef.current?.scrollTop ?? 0)
    + (parentRef.current?.clientHeight ?? rowHeight) / 2;
  const selectedAsset = gridAssets.find((asset) => asset.id === activeId);
  const [viewportSchedule] = useState(() => new PreviewScheduleScope("grid-viewport"));
  const [backgroundSchedule] = useState(() => new PreviewScheduleScope(
    "grid-background",
    { minDispatchIntervalMs: 200 },
  ));
  const scheduleCandidates = useMemo(() => rows.flatMap((row) => {
    const visible = isVisible(row.start, row.end, parentRef.current);
    const distance = Math.abs((row.start + row.end) / 2 - viewportCenter);
    return Array.from({ length: columns }, (_, columnIndex) => {
      const asset = getAsset(row.index * columns + columnIndex - folders.length);
      return asset ? { asset, visible, distance: distance + columnIndex } : undefined;
    }).filter((candidate) => candidate !== undefined);
  }), [getAsset, columns, folders.length, rows, viewportCenter]);
  const viewportIntents = useMemo(
    () => viewportPreviewIntents(scheduleCandidates, selectedAsset),
    [scheduleCandidates, selectedAsset],
  );
  const visibleMetadataPaths = scheduleCandidates
    .filter((candidate) => candidate.visible && candidate.asset.kind !== "video")
    .map((candidate) => candidate.asset.path);
  const visibleMetadataSignature = visibleMetadataPaths.join("\u0000");
  useEffect(() => {
    if (!visibleMetadataPaths.length) return;
    void requestMetadata(visibleMetadataPaths, "visible")
      .then(acceptMetadataProjections)
      .catch(() => undefined);
  }, [visibleMetadataSignature]);
  useEffect(() => {
    // Visible and overscan requests remain active during scrolling. Rust
    // prioritizes the latest viewport and cancels requests after unmount.
    viewportSchedule.reconcile(viewportIntents);
  }, [viewportIntents, viewportSchedule]);

  useEffect(() => {
    if (onOpenFolder) return;
    const timer = window.setTimeout(() => {
      backgroundSchedule.reconcile(backgroundPreviewIntents(gridAssets, activeId));
    }, 150);
    return () => window.clearTimeout(timer);
  }, [activeId, gridAssets, backgroundSchedule, onOpenFolder]);

  useEffect(() => () => {
    viewportSchedule.release();
    backgroundSchedule.release();
  }, [backgroundSchedule, viewportSchedule]);

  useEffect(() => {
    if (!parentRef.current) return;
    const observer = new ResizeObserver(([entry]) => setWidth(entry.contentRect.width));
    observer.observe(parentRef.current);
    return () => observer.disconnect();
  }, []);

  useEffect(() => {
    virtualizer.measure();
  }, [columns, rowHeight, virtualizer]);

  useLayoutEffect(() => {
    // Center the photo restored from the folder exactly once. Later column
    // changes belong to the current selection, not to the restored one.
    if (restoreApplied.current || restoreRowIndex === undefined) return;
    if (pagingByViewport) {
      // The virtualizer applies its initial offset while mounting. Reconcile
      // a distant filmstrip selection once the grid has measured its columns.
      const frame = requestAnimationFrame(() => {
        restoreApplied.current = true;
        if (!isVisible(restoreRowIndex * rowHeight, (restoreRowIndex + 1) * rowHeight, parentRef.current)) {
          virtualizer.scrollToIndex(restoreRowIndex, { align: "center" });
        }
      });
      return () => cancelAnimationFrame(frame);
    }
    if (gridPosition && restoreScroll.current > 0 &&
      isVisible(restoreRowIndex * rowHeight, (restoreRowIndex + 1) * rowHeight, parentRef.current)) {
      restoreApplied.current = true;
      return;
    }
    restoreApplied.current = true;
    virtualizer.scrollToIndex(restoreRowIndex, { align: "center" });
  }, [gridPosition, pagingByViewport, restoreRowIndex, rowHeight, virtualizer]);

  useLayoutEffect(() => {
    if (!locatedPhoto) return;
    if (collapsedLocatedGroup) {
      toggle(collapsedLocatedGroup);
      return;
    }
    if (locatedRow === undefined) return;
    if (gridPosition) gridPosition.focus = locatedPhoto.id;
    restoreFocus.current = locatedPhoto.id;
    virtualizer.scrollToIndex(locatedRow, { align: "auto" });
  }, [collapsedLocatedGroup, gridPosition, locatedPhoto, locatedRow, toggle, virtualizer]);

  useLayoutEffect(() => {
    const key = restoreFocus.current;
    if (!key) return;
    const card = parentRef.current?.querySelector<HTMLButtonElement>(`[data-grid-key="${CSS.escape(key)}"]`);
    if (card) {
      restoreFocus.current = undefined;
      card.focus({ preventScroll: true });
    }
  }, [locatedPhoto, locatedRow, rows]);

  useLayoutEffect(() => {
    const representative = collapsingRepresentativeRef.current;
    if (!representative) return;
    const representativeIndex = gridAssets.findIndex((asset) => asset.path === representative);
    if (representativeIndex < 0) return;
    collapsingRepresentativeRef.current = undefined;
    virtualizer.measure();
    const representativeRow = gridRowForAsset(representativeIndex + folders.length, columns);
    const rowStart = representativeRow * rowHeight;
    if (!isVisible(rowStart, rowStart + rowHeight, parentRef.current)) {
      virtualizer.scrollToIndex(representativeRow, { align: "start" });
    }
  }, [columns, folders.length, gridAssets, rowHeight, virtualizer]);

  useOrientationRetention(thumbnailOrientation, () => {
    // Columns and row height both change with the orientation, so re-measure
    // before scrolling the active photo back inside the viewport.
    virtualizer.measure();
    const activeIndex = findAsset(activeId);
    if (activeIndex === undefined) return;
    virtualizer.scrollToIndex(gridRowForAsset(activeIndex + folders.length, columns), { align: "auto" });
  });

  useEffect(() => {
    const last = rows.at(-1);
    if (viewport && rows.length && last) {
      if (!restoreApplied.current && restoreRowIndex !== undefined &&
          !isVisible(restoreRowIndex * rowHeight, (restoreRowIndex + 1) * rowHeight, parentRef.current)) return;
      const center = Math.floor(viewportCenter / rowHeight) * columns + Math.floor(columns / 2);
      viewport.request(rows[0].index * columns, (last.index + 1) * columns - 1, center);
      return;
    }
    if (last && last.index >= loadedRowCount - 2 && hasNextPage && !isFetchingNextPage) {
      fetchNextPage();
    }
  }, [fetchNextPage, hasNextPage, isFetchingNextPage, loadedRowCount, rows, columns, rowHeight, viewportCenter, viewport, restoreRowIndex]);

  useMarkingShortcuts(gridAssets, keyboardSuppressed || Boolean(folderFocus));

  const stepSelection = useCallback((delta: number) => {
    const folderIndex = folderFocus ? folders.findIndex((folder) => folder.path === folderFocus) : -1;
    const currentPhoto = findAsset(activeId);
    const currentIndex = folderIndex >= 0 ? folderIndex : currentPhoto === undefined ? -1 : folders.length + currentPhoto;
    const nextIndex = currentIndex < 0 ? 0 : currentIndex + delta;
    if (nextIndex < 0) return;
    const folder = folders[nextIndex];
    const asset = getAsset(nextIndex - folders.length);
    if (folder || asset) {
      if (asset) {
        setFolderFocus(undefined);
        select(asset.id);
      } else {
        setFolderFocus(folder.path);
      }
      const key = asset ? asset.id : `folder:${folder.path}`;
      if (gridPosition) gridPosition.focus = key;
      if (onOpenFolder) {
        const button = parentRef.current?.querySelector<HTMLButtonElement>(`[data-grid-key="${CSS.escape(key)}"]`);
        if (button) button.focus({ preventScroll: true });
        else restoreFocus.current = key;
      }
      virtualizer.scrollToIndex(gridRowForAsset(nextIndex, columns), { align: "auto" });
    } else if (viewport && nextIndex < total) {
      viewport.step(nextIndex);
      virtualizer.scrollToIndex(gridRowForAsset(nextIndex, columns), { align: "auto" });
    } else if (!viewport && delta > 0 && hasNextPage && !isFetchingNextPage) {
      fetchNextPage();
    }
  }, [activeId, findAsset, getAsset, total, viewport, columns, fetchNextPage, folderFocus, folders, gridPosition, hasNextPage, isFetchingNextPage, onOpenFolder, select, virtualizer]);

  useEffect(() => {
    if (keyboardSuppressed) return;
    const editableTarget = (target: EventTarget | null) => (
      target instanceof Element
      && Boolean(target.closest("input, textarea, select, [contenteditable='true'], [role='dialog'], [role='menu']"))
    );
    return listenShortcutInput((event) => {
      if ("key" in event && event.isComposing) return;
      if (useWorkspaceStore.getState().settingsOpen || editableTarget(event.target)) return;
      if (matchesAction(event, shortcuts, "grid.moveLeft")) {
        event.preventDefault();
        stepSelection(-1);
      } else if (matchesAction(event, shortcuts, "grid.moveRight")) {
        event.preventDefault();
        stepSelection(1);
      } else if (matchesAction(event, shortcuts, "grid.moveUp")) {
        event.preventDefault();
        stepSelection(-columns);
      } else if (matchesAction(event, shortcuts, "grid.moveDown")) {
        event.preventDefault();
        stepSelection(columns);
      } else if (matchesAction(event, shortcuts, "grid.openLoupe")) {
        if ("key" in event && event.repeat) return;
        const folder = folders.find((candidate) => candidate.path === folderFocus) ??
          (!activeId ? folders[0] : undefined);
        if (folder) {
          event.preventDefault();
          onOpenFolder?.(folder);
          return;
        }
        const focusKey = onOpenFolder && event.target instanceof Element
          ? event.target.closest<HTMLButtonElement>("button[data-grid-key]")?.dataset.gridKey : undefined;
        const target = gridAssets.find((asset) => asset.id === (focusKey ?? activeId))?.id ?? gridAssets[0]?.id;
        if (!target) return;
        event.preventDefault();
        openAsset(target);
      }
    });
  }, [activeId, gridAssets, columns, folderFocus, folders, keyboardSuppressed, onOpenFolder, openAsset, shortcuts, stepSelection]);

  return (
    <div
      className={`asset-scroll virtual-grid--${thumbnailOrientation}`}
      ref={parentRef}
      onScroll={gridPosition ? (event) => {
        if (positionApplied.current) gridPosition.scrollTop = event.currentTarget.scrollTop;
      } : undefined}
    >
      <div className="virtual-grid" style={{ height: virtualizer.getTotalSize() }}>
        {rows.map((row) => (
          <div
            className="virtual-grid__row"
            key={row.key}
            style={{
              gridTemplateColumns: `repeat(${columns}, minmax(0, 1fr))`,
              height: rowHeight,
              transform: `translateY(${row.start}px)`,
            }}
          >
            {Array.from(
              { length: Math.min(columns, assetCount - row.index * columns) },
              (_, columnIndex) => {
                const assetIndex = row.index * columns + columnIndex;
                const folder = folders[assetIndex];
                if (folder) {
                  const key = `folder:${folder.path}`;
                  return <button key={key} data-grid-key={key} type="button"
                    className={`asset-card tag-folder-card${folderFocus === folder.path ? " is-active" : ""}`}
                    title={folder.path} onFocus={() => {
                      setFolderFocus(folder.path);
                      if (gridPosition) gridPosition.focus = key;
                    }}
                    onClick={(event) => event.currentTarget.focus()}
                    onContextMenu={onFolderContextMenu ? (event) => onFolderContextMenu(event, folder) : undefined}
                    onDoubleClick={() => onOpenFolder?.(folder)}
                    onKeyDown={(event) => {
                      if (event.key !== "Enter" || event.repeat) return;
                      event.preventDefault();
                      onOpenFolder?.(folder);
                    }}>
                    <span className="tag-folder-card__icon"><Folder size={34} strokeWidth={1.3} /></span>
                    <span className="asset-card__name">{folder.name}</span>
                    <span className="tag-folder-card__path">{folder.relativePath}</span>
                    <span className="asset-card__meta">{t("tagFolderCount").replace("{count}", folder.count.toLocaleString())}</span>
                  </button>;
                }
                const asset = getAsset(assetIndex - folders.length);
                const priority = isVisible(row.start, row.end, parentRef.current)
                  ? "visible"
                  : "nearby";
                const rowDistance = Math.abs((row.start + row.end) / 2 - viewportCenter);
                const rank = Math.round(rowDistance / rowHeight) * columns + columnIndex;
                const burst = asset ? byMember.get(asset.path) : undefined;
                const burstExpanded = burst ? expanded.has(burst.representative) : false;
                return asset ? (
                  <AssetCard
                    key={asset.id}
                    asset={asset}
                    searchBasePath={searchBasePath}
                    priority={priority}
                    rank={rank}
                    selected={selectedIds.includes(asset.id)}
                    focused={activeId === asset.id}
                    onSelect={handleSelect}
                    onAssetDrag={onAssetDrag}
                    onContextMenu={onAssetContextMenu}
                    onOpen={openAsset}
                    onFocusAsset={onOpenFolder ? focusPhoto : undefined}
                    showMetadata={gridMetadataVisible}
                    resourcesEnabled={resourcesEnabled}
                    burst={burst}
                    burstExpanded={burstExpanded}
                    burstMemberIndex={burst?.members.indexOf(asset.path)}
                    expandBurstLabel={t("expandBurst")}
                    collapseBurstLabel={t("collapseBurst")}
                    collapseBurstText={t("collapse")}
                    onToggleBurst={toggleBurst}
                  />
                ) : (
                  <div className="asset-card-placeholder" key={`placeholder-${assetIndex}`} aria-hidden="true" />
                );
              },
            )}
          </div>
        ))}
      </div>
    </div>
  );
}

export function formatBytes(bytes: number) {
  if (bytes < 1_000_000) return `${(bytes / 1_000).toFixed(0)} KB`;
  return `${(bytes / 1_000_000).toFixed(1)} MB`;
}

function isVisible(start: number, end: number, scrollElement: HTMLElement | null) {
  if (!scrollElement) return true;
  return end > scrollElement.scrollTop && start < scrollElement.scrollTop + scrollElement.clientHeight;
}
