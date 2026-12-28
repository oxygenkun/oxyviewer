import { useVirtualizer } from "@tanstack/react-virtual";
import { useQuery } from "@tanstack/react-query";
import { memo, useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState } from "react";
import { FILMSTRIP_GAP, filmstripItemWidth, filmstripWindow, orderVisibleFilmstripItems, shouldFetchFilmstripPage } from "@/lib/preview/loupe";
import { requestMetadata } from "@/lib/api";
import { getBatchedAssetTags } from "@/lib/assets/assetTagBatch";
import { acceptMetadataProjections } from "@/lib/projection/metadataProjection";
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
  const filmstripVirtualizer = useVirtualizer({
    count: total,
    estimateSize: () => filmstripItemSize,
    gap: FILMSTRIP_GAP,
    getScrollElement: () => filmstripRef.current,
    horizontal: true,
    overscan: 12,
  });
  const virtualFilmstripItems = filmstripVirtualizer.getVirtualItems();
  const { slots, byId } = useMemo(
    () => filmstripWindow(virtualFilmstripItems, getAsset),
    [virtualFilmstripItems, getAsset],
  );
  const filmstripViewportStart = filmstripRef.current?.scrollLeft ?? 0;
  const filmstripViewportEnd = filmstripViewportStart + (filmstripRef.current?.clientWidth ?? 0);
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
  const visibleMetadataPaths = visibleFilmstripAssets.filter(asset => asset.kind !== "video").map((asset) => asset.path);
  const visibleMetadataSignature = visibleMetadataPaths.join("\u0000");
  useEffect(() => {
    if (!visibleMetadataPaths.length) return;
    void requestMetadata(visibleMetadataPaths, "visible")
      .then(acceptMetadataProjections)
      .catch(() => undefined);
  }, [visibleMetadataSignature]);

  const filmstripScheduleIntents = useMemo(() => filmstripPreviewIntents(
    slots.flatMap(({ item, asset }) => {
      return asset ? [{
        asset,
        visible: visibleFilmstripIdSet.has(asset.id),
        distance: Math.abs((item.start + item.end) / 2 - (filmstripViewportStart + filmstripViewportEnd) / 2),
      }] : [];
    }),
    active,
  ), [active, slots, visibleFilmstripIdSet, filmstripViewportStart, filmstripViewportEnd]);
  useEffect(() => {
    filmstripSchedule.reconcile(filmstripScheduleIntents);
  }, [filmstripSchedule, filmstripScheduleIntents]);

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
                selected={selection.has(asset.id)}
                onSelect={handleSelect}
                onContextMenu={onAssetContextMenu}
                onAssetDrag={onAssetDrag}
                rank={viewportRankById.get(asset.id)
                  ?? visibleFilmstripIds.length + Math.abs(item.index - activeIndex)}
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
        enabled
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
