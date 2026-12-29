import { observeElementOffset, useVirtualizer } from "@tanstack/react-virtual";
import { useQuery } from "@tanstack/react-query";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { SCROLL_MOTION } from "@/generated/contracts";
import { ScrollMotion } from "@/lib/browse/scrollMotion";
import { FILMSTRIP_GAP, filmstripItemWidth, filmstripWindow, orderVisibleFilmstripItems, shouldFetchFilmstripPage } from "@/lib/preview/loupe";
import { getBatchedAssetTags } from "@/lib/assets/assetTagBatch";
import { useVisibleMetadata } from "@/lib/hooks/useVisibleMetadata";
import { filmstripPreviewIntents, PreviewScheduleScope } from "@/lib/preview/previewScheduling";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";
import { AssetMetadataBadges } from "@/components/common/AssetMetadataBadges";
import { FilmstripPreviewPreloader } from "@/components/loupe/FilmstripPreviewPreloader";
import { Thumbnail } from "./Thumbnail";
import { installFilmstripWheel } from "@/lib/ui/filmstripWheel";
import { useOrientationRetention } from "@/lib/hooks/useOrientationRetention";
import type { ViewportAssets } from "@/lib/hooks/useViewportAssets";
import { useAssetDrag } from "@/lib/hooks/useAssetDrag";

const OVERSCAN = 12;
const JUMP_LEAD = OVERSCAN - 2;

interface FilmstripProps {
  active: AssetSummary;
  assets: AssetSummary[];
  viewport?: ViewportAssets;
  nearbyPreviewAssets: AssetSummary[];
  total: number;
  fetchNextPage: () => void;
  hasNextPage: boolean;
  isFetchingNextPage: boolean;
  onAssetContextMenu: (event: React.MouseEvent, asset: AssetSummary) => void;
  onAssetDrag: (asset: AssetSummary) => void;
}

export const Filmstrip = memo(function Filmstrip({ active, assets, viewport, nearbyPreviewAssets, total, fetchNextPage,
  hasNextPage, isFetchingNextPage, onAssetContextMenu, onAssetDrag }: FilmstripProps) {
  const select = useWorkspaceStore((state) => state.select);
  const selectRange = useWorkspaceStore((state) => state.selectRange);
  const selectedIds = useWorkspaceStore((state) => state.selectedIds);
  const selection = useMemo(() => new Set(selectedIds), [selectedIds]);
  const filmstripHeight = useWorkspaceStore((state) => state.filmstripHeight);
  const thumbnailOrientation = useWorkspaceStore((state) => state.thumbnailOrientation);
  const loupeMetadataVisible = useWorkspaceStore((state) => state.loupeMetadataVisible);
  const filmstripRef = useRef<HTMLDivElement>(null);
  const indexOf = viewport?.indexOf;
  const activeIndex = useMemo(() => indexOf?.(active.id) ?? assets.indexOf(active), [indexOf, active, assets]);
  const getAsset = useCallback((index: number) => viewport ? viewport.at(index) : assets[index], [assets, viewport]);
  const handleSelect = useCallback((id: string, additive: boolean, range: boolean) => {
    if (range && viewport) viewport.range(id, additive);
    else if (range) selectRange(assets.map((asset) => asset.id), id, additive);
    else select(id, additive);
  }, [assets, select, selectRange, viewport]);
  const [filmstripSchedule] = useState(() => new PreviewScheduleScope("loupe-filmstrip"));
  const filmstripItemSize = filmstripItemWidth(filmstripHeight, thumbnailOrientation);
  const [motion] = useState(() => new ScrollMotion());
  const filmstripVirtualizer = useVirtualizer({
    isScrollingResetDelay: SCROLL_MOTION.idleMs,
    observeElementOffset: (instance, notify) => observeElementOffset(instance, (offset, scrolling) => {
      const delta = scrolling ? offset - (instance.scrollOffset ?? 0) : undefined;
      motion.observe(delta, instance.scrollRect?.width ?? 0, performance.now());
      notify(offset, scrolling);
    }),
    count: total,
    estimateSize: () => filmstripItemSize,
    gap: FILMSTRIP_GAP,
    getScrollElement: () => filmstripRef.current,
    horizontal: true,
    overscan: OVERSCAN,
  });
  const virtualFilmstripItems = filmstripVirtualizer.getVirtualItems();
  const { slots, byId } = useMemo(
    () => filmstripWindow(virtualFilmstripItems, getAsset),
    [virtualFilmstripItems, getAsset],
  );
  const filmstripViewportStart = filmstripRef.current?.scrollLeft ?? 0;
  const width = filmstripRef.current?.clientWidth ?? 0;
  const filmstripViewportEnd = filmstripViewportStart + width;
  const pitch = filmstripItemSize + FILMSTRIP_GAP;
  const direction = filmstripVirtualizer.isScrolling && (motion.speed === "jump" || motion.speed === "fast")
    ? filmstripVirtualizer.scrollDirection : null;
  // Keep all trailing cards for a reversal. Only the far leading edge
  // waits for a continuous step or idle notification after a jump.
  const jumping = motion.speed === "jump" && width > 0;
  const startAfter = jumping && direction === "backward" ? filmstripViewportStart - JUMP_LEAD * pitch : -Infinity;
  const startBefore = jumping && direction === "forward" ? filmstripViewportEnd + JUMP_LEAD * pitch : Infinity;
  const canStart = useCallback((id: string, start: number, end: number) =>
    id === active.id || (end > startAfter && start < startBefore), [active.id, startAfter, startBefore]);
  const distance = useCallback((start: number, end: number) => {
    const behind = direction === "forward" ? end <= filmstripViewportStart
      : direction === "backward" && start >= filmstripViewportEnd;
    return Math.abs((start + end) / 2 - (filmstripViewportStart + filmstripViewportEnd) / 2) + (behind ? pitch : 0);
  }, [direction, filmstripViewportStart, filmstripViewportEnd, pitch]);
  const nextVisibleFilmstripIds = orderVisibleFilmstripItems(
    slots.flatMap(({ item, asset }) => {
      return asset ? [{ id: asset.id, start: item.start, end: item.end }] : [];
    }),
    filmstripViewportStart,
    filmstripViewportEnd,
  );
  const filmstripIdsRef = useRef(nextVisibleFilmstripIds);
  if (filmstripIdsRef.current.join("\0") !== nextVisibleFilmstripIds.join("\0")) {
    filmstripIdsRef.current = nextVisibleFilmstripIds;
  }
  const visibleFilmstripIds = filmstripIdsRef.current;
  useLayoutEffect(() => { filmstripVirtualizer.measure(); }, [filmstripItemSize, filmstripVirtualizer]);
  // Keep the active thumbnail framed through selection moves.
  useLayoutEffect(() => {
    if (activeIndex >= 0) filmstripVirtualizer.scrollToIndex(activeIndex, { align: "auto" });
  }, [active.id, activeIndex, filmstripVirtualizer]);
  useOrientationRetention(thumbnailOrientation, () => {
    // Portrait and landscape filmstrip items have different widths.
    if (activeIndex >= 0) filmstripVirtualizer.scrollToIndex(activeIndex, { align: "auto" });
  });
  useEffect(() => {
    const element = filmstripRef.current;
    return element ? installFilmstripWheel(element) : undefined;
  }, []);
  const preloadAssets = useMemo(() => [
    ...nearbyPreviewAssets,
    ...visibleFilmstripIds.flatMap((id) => byId.get(id) ?? [])
      .filter((asset) => !nearbyPreviewAssets.some((nearby) => nearby.id === asset.id)),
  ], [byId, nearbyPreviewAssets, visibleFilmstripIds]);

  const visibleFilmstripIdSet = useMemo(
    () => new Set(visibleFilmstripIds),
    [visibleFilmstripIds],
  );
  const viewportRankById = useMemo(
    () => new Map(visibleFilmstripIds.map((id, index) => [id, index])),
    [visibleFilmstripIds],
  );
  const visibleFilmstripAssets = useMemo(() => {
    return [active, ...visibleFilmstripIds
      .filter((id) => id !== active.id)
      .flatMap((id) => byId.get(id) ?? [])];
  }, [active, byId, visibleFilmstripIds]);
  useVisibleMetadata(visibleFilmstripAssets);

  useEffect(() => filmstripSchedule.reconcileViewport(
    slots.flatMap(({ item, asset }) => {
      return asset && canStart(asset.id, item.start, item.end) ? [{
        asset,
        visible: visibleFilmstripIdSet.has(asset.id),
        distance: distance(item.start, item.end),
      }] : [];
    }),
    items => filmstripPreviewIntents(items, active),
  ), [filmstripSchedule, active, slots, visibleFilmstripIdSet, distance, canStart]);

  useEffect(() => () => {
    filmstripSchedule.release();
  }, [filmstripSchedule]);

  useEffect(() => {
    if (viewport && virtualFilmstripItems.length) {
      viewport.request(virtualFilmstripItems[0].index, virtualFilmstripItems.at(-1)!.index,
        virtualFilmstripItems[Math.floor(virtualFilmstripItems.length / 2)].index);
      return;
    }
    if (shouldFetchFilmstripPage(
      virtualFilmstripItems.at(-1)?.index,
      assets.length,
      hasNextPage,
      isFetchingNextPage,
    )) {
      fetchNextPage();
    }
  }, [assets.length, fetchNextPage, hasNextPage, isFetchingNextPage, virtualFilmstripItems, viewport]);

  return (<>
    <FilmstripPreviewPreloader assets={preloadAssets} nearbyAssets={nearbyPreviewAssets} />
      <div
        className={`filmstrip filmstrip--${thumbnailOrientation}`}
        ref={filmstripRef}
      >
        <div
          className="filmstrip__track"
          style={{ width: filmstripVirtualizer.getTotalSize() }}
        >
          {slots.map(({ item, asset }) => {
            if (!asset) {
              return (
                <span
                  aria-hidden="true"
                  className="filmstrip__placeholder"
                  key={item.key}
                  style={{
                    transform: `translateX(${item.start}px)`,
                    width: item.size,
                  }}
                />
              );
            }
            return (
              <FilmstripItem
                key={asset.id}
                active={active.id === asset.id}
                asset={asset}
                canStartThumbnail={canStart(asset.id, item.start, item.end)}
                selected={selection.has(asset.id)}
                onSelect={handleSelect}
                onContextMenu={onAssetContextMenu}
                onAssetDrag={onAssetDrag}
                rank={viewportRankById.get(asset.id)
                  ?? visibleFilmstripIds.length + (direction
                    ? Math.round(distance(item.start, item.end) / pitch) : Math.abs(item.index - activeIndex))}
                showMetadata={loupeMetadataVisible}
                start={item.start}
                size={item.size}
                visible={visibleFilmstripIdSet.has(asset.id)}
              />
            );
          })}
        </div>
        {isFetchingNextPage ? <span className="filmstrip__loading">Loading...</span> : null}
      </div>
  </>);
});

interface FilmstripItemProps {
  active: boolean;
  asset: AssetSummary;
  canStartThumbnail: boolean;
  selected: boolean;
  onSelect: (id: string, additive: boolean, range: boolean) => void;
  onContextMenu: (event: React.MouseEvent, asset: AssetSummary) => void;
  onAssetDrag: (asset: AssetSummary) => void;
  rank: number;
  showMetadata: boolean;
  start: number;
  size: number;
  visible: boolean;
}

const FilmstripItem = memo(function FilmstripItem({
  active,
  asset,
  canStartThumbnail,
  selected,
  onSelect,
  onContextMenu,
  onAssetDrag,
  rank,
  showMetadata,
  start,
  size,
  visible,
}: FilmstripItemProps) {
  // Crossing the margin must not cancel a mounted request during a reversal.
  const [admitted, setAdmitted] = useState(canStartThumbnail);
  if (!admitted && canStartThumbnail) setAdmitted(true);
  const drag = useAssetDrag(asset, onAssetDrag);
  const onClick = useCallback((event: React.MouseEvent) => {
    onSelect(asset.id, event.metaKey || event.ctrlKey, event.shiftKey);
  }, [onSelect, asset.id]);
  const handleContextMenu = useCallback((event: React.MouseEvent) => onContextMenu(event, asset), [onContextMenu, asset]);
  const style = useMemo(() => ({ transform: `translateX(${start}px)`, width: size }), [start, size]);
  const tagsQuery = useQuery({
    queryKey: ["asset-tag-assignments", [asset.path]],
    queryFn: ({ signal }) => getBatchedAssetTags(asset.path, signal),
    enabled: visible || active,
    staleTime: Infinity,
  });
  const tags = (tagsQuery.data ?? []).filter((assignment) => assignment.assignedCount > 0);
  return (
    <button
      {...drag}
      data-filmstrip-asset-id={asset.id}
      className={`${selected ? "is-selected" : ""}${active ? " is-active" : ""}`}
      onClick={onClick}
      onContextMenu={handleContextMenu}
      style={style}
      title={asset.name}
    >
      <Thumbnail
        asset={asset}
        enabled={admitted}
        priority={active ? "loupe" : visible ? "visible" : "nearby"}
        rank={rank}
      />
      {showMetadata || tags.length > 0 ? (
        <span className="filmstrip__metadata">
          {showMetadata ? <AssetMetadataBadges asset={asset} /> : null}
          <span className="filmstrip__tags" title={tags.map(({ tag }) => tag.path.replaceAll("|", " › ")).join("\n")}>
            {tags.map(({ tag }) => <span key={tag.id}>{tag.name}</span>)}
          </span>
        </span>
      ) : null}
      <span className="filmstrip__name">{asset.name}</span>
    </button>
  );
});
