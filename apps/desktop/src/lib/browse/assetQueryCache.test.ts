import { InfiniteQueryObserver, QueryClient } from "@tanstack/react-query";
import { describe, expect, it, vi } from "vitest";
import type { AssetSummary, Page } from "@/types";
import { directoryRefreshes, removeAssetFromInfiniteData } from "./assetQueryCache";

describe("directoryRefreshes", () => {
  const update = { sessionId: "session", directory: "/photos", replacedSnapshotRevision: 0 };
  const page = (snapshotRevision: number | null) => ({ snapshotRevision, items: [], total: 0 });

  it("refreshes once when validation finishes before revision zero is installed", async () => {
    const client = new QueryClient();
    const refreshes = directoryRefreshes(client);
    let finish!: (value: ReturnType<typeof page>) => void;
    const initial = new Promise<ReturnType<typeof page>>(resolve => { finish = resolve; });
    const load = vi.fn(async () => page(1)).mockReturnValueOnce(initial);
    const observer = new InfiniteQueryObserver(client, {
      queryKey: ["assets", "session", "/photos", { sort: "name" }],
      queryFn: load,
      initialPageParam: 0,
      getNextPageParam: () => undefined,
      staleTime: Infinity,
    });
    const unsubscribe = observer.subscribe(() => {});
    try {
      refreshes.accept(update);
      refreshes.accept(update);
      expect(load).toHaveBeenCalledTimes(1);
      finish(page(0));
      await vi.waitFor(() => expect(observer.getCurrentResult().data?.pages[0].snapshotRevision).toBe(1));
      refreshes.accept(update);
      expect(load).toHaveBeenCalledTimes(2);
    } finally {
      unsubscribe();
      refreshes.dispose();
      client.clear();
    }
  });

  it("uses the underlying directory revision to refresh a pinned search", () => {
    const client = new QueryClient();
    const refreshes = directoryRefreshes(client);
    const key = ["assets", "session", "/photos", { search: "test" }];
    try {
      client.setQueryData(key, { pages: [{ ...page(2 ** 52), directoryRevision: 0 }] });
      refreshes.accept(update);
      expect(client.getQueryState(key)?.isInvalidated).toBe(true);
    } finally {
      refreshes.dispose();
      client.clear();
    }
  });

  it("invalidates only matching snapshot pages across the three browse caches", () => {
    const client = new QueryClient();
    const refreshes = directoryRefreshes(client);
    const cases = [
      { key: ["assets", "session", "/photos", { sort: "name" }], revision: 0, stale: true },
      { key: ["preload-assets", "session", "/photos"], revision: 0, stale: true },
      { key: ["progressive-metadata-assets", "session", "/photos"], revision: 0, stale: true },
      { key: ["assets", "session", "/photos", { sort: "size" }], revision: 1, stale: false },
      { key: ["assets", "session", "/photos", { search: "photo" }], revision: null, stale: false },
      { key: ["assets", "session", "/other"], revision: 0, stale: false },
      { key: ["assets", "other", "/photos"], revision: 0, stale: false },
    ];
    try {
      for (const { key, revision } of cases) client.setQueryData(key, { pages: [page(revision)] });
      refreshes.accept(update);
      for (const { key, stale } of cases) expect(client.getQueryState(key)?.isInvalidated).toBe(stale);
    } finally {
      refreshes.dispose();
      client.clear();
    }
  });

  it("lets an in-flight continuation settle before refreshing from page one", async () => {
    const client = new QueryClient();
    const refreshes = directoryRefreshes(client);
    let finish!: () => void;
    const continuation = new Promise<void>(resolve => { finish = resolve; });
    const offsets: number[] = [];
    const observer = new InfiniteQueryObserver(client, {
      queryKey: ["assets", "session", "/photos"],
      initialPageParam: 0,
      queryFn: async ({ pageParam }) => {
        offsets.push(pageParam);
        if (pageParam === 1) await continuation;
        return { ...page(offsets.length < 3 ? 0 : 1), nextCursor: offsets.length === 1 ? 1 : null };
      },
      getNextPageParam: last => last.nextCursor,
    });
    const unsubscribe = observer.subscribe(() => {});
    try {
      await vi.waitFor(() => expect(observer.getCurrentResult().hasNextPage).toBe(true));
      const loading = observer.fetchNextPage();
      refreshes.accept(update);
      expect(offsets).toEqual([0, 1]);
      finish();
      await loading;
      await vi.waitFor(() => expect(observer.getCurrentResult().data?.pages[0].snapshotRevision).toBe(1));
      expect(offsets).toEqual([0, 1, 0]);
      expect(observer.getCurrentResult().data?.pages).toHaveLength(1);
    } finally {
      unsubscribe();
      refreshes.dispose();
      client.clear();
    }
  });
});

const asset = (id: string, path = `/photos/${id}.jpg`): AssetSummary => ({
  id,
  path,
  name: `${id}.jpg`,
  extension: "jpg",
  kind: "jpeg",
  sizeBytes: 100,
  modifiedAtMs: 1,
  hasSidecar: false,
});

describe("removeAssetFromInfiniteData", () => {
  it("removes one asset across cached pages and updates the shared total", () => {
    const first: Page<AssetSummary> = {
      items: [asset("a"), asset("b")],
      nextCursor: 2,
      total: 3,
      snapshotRevision: 7,
    };
    const second: Page<AssetSummary> = {
      items: [asset("c")],
      total: 3,
      snapshotRevision: 7,
    };
    const result = removeAssetFromInfiniteData(
      { pages: [first, second], pageParams: [{ offset: 0 }, { offset: 2, snapshotRevision: 7 }] },
      "/photos/b.jpg",
    );

    expect(result?.pages.map((page) => page.items.map((item) => item.id))).toEqual([["a"], ["c"]]);
    expect(result?.pages.map((page) => page.total)).toEqual([2, 2]);
    expect(result?.pageParams).toEqual([{ offset: 0 }, { offset: 2, snapshotRevision: 7 }]);
  });

  it("preserves the data identity when the path is absent", () => {
    const data = {
      pages: [{ items: [asset("a")], total: 1 }],
      pageParams: [{ offset: 0 }],
    };

    expect(removeAssetFromInfiniteData(data, "/photos/missing.jpg")).toBe(data);
  });
});
