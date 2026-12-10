import { useInfiniteQuery, useQuery, useQueryClient } from "@tanstack/react-query";
import { useCallback, useDeferredValue, useEffect, useMemo, useRef, useState } from "react";
import { getTagBrowsePage, getTagBrowseRevision, getTagBrowseTree, getTagScanStatus, onTagScanProgress } from "@/lib/api";
import { isSameOrDescendantPath, parentFolderPath, relativeFolderPath } from "@/lib/browse/folderPaths";
import { loadTagFolderLayout, saveTagFolderLayout } from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "@/store";
import type { AssetMarkingFilters, AssetSort, AssetSummary, SortDirection, TagBrowseQuery, TagFolderLayout, TagMatchMode } from "@/types";

export interface TagDirectory {
  path: string;
  root: string;
}

interface ViewInput {
  enabled: boolean;
  activeId?: string;
  inLoupe: boolean;
  hiddenPaths: ReadonlySet<string>;
}

export function useTagBrowse({ enabled, activeId, inLoupe, hiddenPaths }: ViewInput) {
  const client = useQueryClient();
  const [tagKey, setTagKey] = useState<string | null>(null);
  const [location, setLocation] = useState<TagDirectory>();
  const [sort, setSort] = useState<AssetSort>("name");
  const [direction, setDirection] = useState<SortDirection>("ascending");
  const [layout, setLayout] = useState(loadTagFolderLayout);
  const [search, setSearch] = useState("");
  const [searchTags, setSearchTags] = useState<string[]>([]);
  const [searchTagMatch, setSearchTagMatch] = useState<TagMatchMode>("all");
  const filename = useDeferredValue(search.trim());
  const [filters, setFilters] = useState<AssetMarkingFilters>({ minimumRating: null, colorLabels: [], pickLabels: [] });
  const revision = useQuery({
    queryKey: ["tag-browse-revision"], queryFn: getTagBrowseRevision, enabled, refetchInterval: 1000,
  });
  const tree = useQuery({
    queryKey: ["tag-browse-tree", revision.data],
    queryFn: getTagBrowseTree,
    enabled: enabled && revision.data !== undefined,
    staleTime: Infinity,
    placeholderData: (previous) => previous,
  });
  const restoredRoot = location && tree.data?.roots
    .filter((root) => isSameOrDescendantPath(root, location.path))
    .sort((left, right) => right.length - left.length)[0];
  const root = location && (tree.data?.roots.includes(location.root) ? location.root : restoredRoot);
  const directory = root ? location?.path : undefined;
  const request: TagBrowseQuery = {
    revision: tree.data?.revision ?? "", tagKey, directory: directory ?? null,
    root: root ?? null, sort, direction, layout, search: filename || null,
    tagKeys: searchTags, tagMatch: searchTagMatch, ...filters,
  };
  const scope = JSON.stringify([tagKey, directory, root, sort, direction, layout, filename, searchTags, searchTagMatch, filters]);
  const page = useInfiniteQuery({
    queryKey: ["tag-browse-page", scope, request.revision],
    queryFn: ({ pageParam }) => getTagBrowsePage(request, pageParam),
    initialPageParam: 0,
    getNextPageParam: (last) => last.nextCursor ?? undefined,
    enabled: enabled && Boolean(tree.data) && !tree.isPlaceholderData,
    staleTime: Infinity,
    gcTime: 30_000,
    retry: false,
    placeholderData: (previous, previousQuery) => previousQuery?.queryKey[1] === scope ? previous : undefined,
  });

  useEffect(() => {
    if (!enabled || !String(page.error).includes("tag browse revision changed")) return;
    void revision.refetch();
  }, [enabled, page.error, revision.refetch]);

  const items = useMemo(() => page.data?.pages.flatMap((part) => part.items), [page.data]);
  const assets = useMemo(() => items?.flatMap((item) =>
    item.type === "asset" && !hiddenPaths.has(item.asset.path) ? [item.asset] : []) ?? [], [items, hiddenPaths]);
  const folders = useMemo(() => items?.flatMap((item) => item.type === "folder" ? [item.folder] : []) ?? [], [items]);
  const hiddenCount = (items?.length ?? 0) - assets.length - folders.length;
  const total = Math.max(0, (page.data?.pages[0]?.total ?? 0) - hiddenCount);
  const photoCount = Math.max(0, (page.data?.pages[0]?.photoCount ?? 0) - hiddenCount);
  const fetchNextPage = useCallback(() => {
    if (page.isPlaceholderData || page.isError) return;
    void page.fetchNextPage({ cancelRefetch: false });
  }, [page.fetchNextPage, page.isError, page.isPlaceholderData]);

  const activeIndex = assets.findIndex((asset) => asset.id === activeId);
  const active = assets[activeIndex];
  const lastActive = useRef<{ scope: string; asset: AssetSummary; index: number }>(undefined);
  useEffect(() => {
    if (enabled && active) lastActive.current = { scope, asset: active, index: activeIndex };
  }, [active, activeIndex, enabled, scope]);
  const previous = lastActive.current?.scope === scope && lastActive.current.asset.id === activeId
    && !hiddenPaths.has(lastActive.current.asset.path) ? lastActive.current : undefined;
  const held = inLoupe && !active ? previous : undefined;
  // A new revision can move a selected photo to a different page. Restore
  // through its old position before deciding where the Loupe should continue.
  useEffect(() => {
    if (enabled && previous && activeIndex < 0 && page.hasNextPage && !page.isFetchingNextPage &&
      assets.length <= previous.index) {
      fetchNextPage();
    }
  }, [activeIndex, assets.length, enabled, fetchNextPage, inLoupe, page.hasNextPage, page.isFetchingNextPage, previous]);

  useEffect(() => {
    if (!enabled || inLoupe || !previous || activeIndex >= 0 || page.hasNextPage || page.isFetching || page.isPlaceholderData || !page.data) return;
    const state = useWorkspaceStore.getState();
    const nearest = assets[Math.min(previous.index, assets.length - 1)];
    if (nearest) state.select(nearest.id); else state.clearSelection();
  }, [activeIndex, assets, enabled, inLoupe, page.data, page.hasNextPage, page.isFetching, page.isPlaceholderData, previous]);

  const resetSelection = useCallback(() => {
    const state = useWorkspaceStore.getState();
    state.setView("grid");
    state.clearSelection();
  }, []);
  const show = useCallback((directory?: TagDirectory) => {
    setLocation(directory);
    resetSelection();
  }, [resetSelection]);
  const selectTag = useCallback((key: string | null) => {
    if (key === tagKey) {
      if (location) show();
      return;
    }
    setTagKey(key);
    show();
  }, [location, show, tagKey]);
  const selectLayout = (next: TagFolderLayout) => {
    setLayout(next);
    saveTagFolderLayout(next);
    show();
  };
  const changeFilters = (next: AssetMarkingFilters) => {
    setFilters(next);
    resetSelection();
  };
  const changeSearch = (next: string) => {
    setSearch(next);
    if (next.trim() !== search.trim()) resetSelection();
  };
  const changeSearchTags = (next: string[]) => {
    setSearchTags(next);
    resetSelection();
  };
  const changeSearchTagMatch = (next: TagMatchMode) => {
    setSearchTagMatch(next);
    if (next !== searchTagMatch) resetSelection();
  };
  const clearTagSearch = () => {
    setSearch("");
    setSearchTags([]);
    setSearchTagMatch("all");
    resetSelection();
  };
  const toggleDirection = () => setDirection((current) => current === "ascending" ? "descending" : "ascending");

  const scan = useQuery({ queryKey: ["tag-scan-status"], queryFn: getTagScanStatus, enabled });
  useEffect(() => {
    if (!enabled) return;
    let disposed = false;
    let unlisten: (() => void) | undefined;
    void onTagScanProgress((status) => {
      if (disposed) return;
      client.setQueryData(["tag-scan-status"], status);
      if (!status.running) {
        void client.invalidateQueries({ queryKey: ["tag-browse-revision"] });
        void client.invalidateQueries({ queryKey: ["tag-browse-page"] });
      }
    }).then((stop) => { if (disposed) stop(); else unlisten = stop; });

    return () => { disposed = true; unlisten?.(); };
  }, [client, enabled]);

  return {
    tagKey, tag: tree.data?.nodes.find((node) => node.key === tagKey), selectTag,
    tree: tree.data, scan: scan.data, directory, root, scope, show, sort, setSort, direction, toggleDirection,
    search, searchTags, searchTagMatch, changeSearch, changeSearchTags, changeSearchTagMatch, clearTagSearch,
    layout, selectLayout, filters, changeFilters,
    assets, folders, active, held, total, photoCount, activeIndex, fetchNextPage,
    hasNextPage: page.hasNextPage && !page.isPlaceholderData, isFetchingNextPage: page.isFetchingNextPage,
    loading: !page.data && (revision.isPending || tree.isPending || tree.isPlaceholderData || page.isPending),
    error: revision.error ?? tree.error ?? page.error,
    retry: () => { void revision.refetch(); void tree.refetch(); void page.refetch(); },
  };
}

export type TagBrowseView = ReturnType<typeof useTagBrowse>;

export function tagBreadcrumbs(root: string, directory: string): TagDirectory[] {
  const result: TagDirectory[] = [];
  let path = directory;
  while (isSameOrDescendantPath(root, path)) {
    if (relativeFolderPath(root, path) === ".") {
      result.push({ path: root, root });
      break;
    }
    result.push({ path, root });
    const parent = parentFolderPath(path);
    if (parent === path) break;
    path = parent;
  }
  return result.reverse();
}
