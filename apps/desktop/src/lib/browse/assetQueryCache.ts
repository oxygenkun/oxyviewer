import type { InfiniteData, Query, QueryClient } from "@tanstack/react-query";
import type { AssetSummary, DirectoryBrowseProgress, Page } from "@/types";

/** Wait for an in-flight page to commit before comparing the first page's
 * revision. Invalidating a pending initial fetch can just reuse that fetch. */
export function directoryRefreshes(client: QueryClient) {
  const cache = client.getQueryCache();
  const pending = new WeakMap<Query, Set<number>>();

  function refresh(query: Query, revisions: Set<number>) {
    const data = query.state.data as InfiniteData<Page<AssetSummary>> | undefined;
    const revision = data?.pages[0]?.directoryRevision ?? data?.pages[0]?.snapshotRevision;
    if (revision == null || !revisions.has(revision) || query.state.isInvalidated) return;
    void client.invalidateQueries({ queryKey: query.queryKey, exact: true });
  }

  const dispose = cache.subscribe(({ type, query }) => {
    if (type !== "updated" || query.state.fetchStatus !== "idle") return;
    const revisions = pending.get(query);
    if (!revisions) return;
    pending.delete(query);
    refresh(query, revisions);
  });

  function accept(update: Pick<DirectoryBrowseProgress, "sessionId" | "directory" | "replacedSnapshotRevision">) {
    const { sessionId, directory, replacedSnapshotRevision } = update;
    if (replacedSnapshotRevision == null) return;
    for (const key of ["assets", "preload-assets", "progressive-metadata-assets"]) {
      for (const query of cache.findAll({ queryKey: [key, sessionId, directory] })) {
        const revisions = pending.get(query) ?? new Set<number>();
        revisions.add(replacedSnapshotRevision);
        if (query.state.fetchStatus === "idle") refresh(query, revisions);
        else pending.set(query, revisions);
      }
    }
  }
  return { accept, dispose };
}

/**
 * Removes a successfully deleted asset from a paged listing immediately.
 * The authoritative refetch can then run without leaving a stale tile visible.
 */
export function removeAssetFromInfiniteData(
  data: InfiniteData<Page<AssetSummary>, unknown> | undefined,
  path: string,
): InfiniteData<Page<AssetSummary>, unknown> | undefined {
  if (!data) return data;

  let removed = false;
  const pages = data.pages.map((page) => {
    const items = page.items.filter((asset) => asset.path !== path);
    if (items.length === page.items.length) return page;
    removed = true;
    return { ...page, items };
  });
  if (!removed) return data;

  return {
    ...data,
    pages: pages.map((page) => ({ ...page, total: Math.max(0, page.total - 1) })),
  };
}
