// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AssetSummary, MetadataProjection } from "@/types";
import {
  acceptMetadataProjection,
  acceptMetadataProjections,
  applyMetadataProjectionPatch,
  invalidateMetadataAsset,
  invalidateMetadataDirectory,
  observeVisibleMetadata,
  projectAssetMetadata,
  queueMetadataProjection,
  flushMetadataProjections,
  useMetadataProjectionStore,
} from "./metadataProjection";

const asset: AssetSummary = {
  id: "one",
  path: "C:\\photos\\one.HIF",
  name: "one.HIF",
  extension: "HIF",
  kind: "heif",
  sizeBytes: 100,
  modifiedAtMs: 1,
  hasSidecar: false,
};

const projection = (stateRevision: number, rating?: number): MetadataProjection => ({
  path: asset.path,
  sourceRevision: "source-1",
  stateRevision,
  validAt: stateRevision,
  status: "ready",
  rating: rating ?? null,
  colorLabel: rating ? "Red" : null,
  pickLabel: rating ? "accepted" : undefined,
});

describe("metadata projection mirror", () => {
  beforeEach(() => {
    flushMetadataProjections();
    useMetadataProjectionStore.setState({ records: {} });
  });

  it("retains asset identity for unchanged visible metadata", () => {
    expect(projectAssetMetadata(asset, projection(1))).toBe(asset);
    const first = projectAssetMetadata(asset, projection(2, 4));
    expect(projectAssetMetadata(asset, projection(3, 4))).toBe(first);
    const newSource = { ...asset, sizeBytes: 200 };
    expect(projectAssetMetadata(newSource, projection(3, 4))).not.toBe(first);
    expect(projectAssetMetadata(newSource, projection(3, 4)).sizeBytes).toBe(200);
  });

  it("batches notifications by newest revision and drops invalidated pending paths", () => {
    let updates = 0;
    const unsubscribe = useMetadataProjectionStore.subscribe(() => { updates += 1; });
    queueMetadataProjection(projection(3, 5));
    queueMetadataProjection(projection(2, 1));
    queueMetadataProjection({ ...projection(1, 2), path: "C:\\other\\two.jpg" });
    expect(updates).toBe(0);
    flushMetadataProjections();
    expect(updates).toBe(1);
    expect(useMetadataProjectionStore.getState().records[asset.path].rating).toBe(5);
    queueMetadataProjection(projection(4, 1));
    invalidateMetadataDirectory("C:\\photos");
    flushMetadataProjections();
    expect(useMetadataProjectionStore.getState().records[asset.path]).toBeUndefined();
    expect(useMetadataProjectionStore.getState().records["C:\\other\\two.jpg"]).toBeDefined();
    unsubscribe();
  });

  it("rejects a late older revision", () => {
    acceptMetadataProjection(projection(2, 5));
    acceptMetadataProjection(projection(1, 1));

    const current = useMetadataProjectionStore.getState().records[asset.path];
    expect(current.rating).toBe(5);
    expect(current.pickLabel).toBe("accepted");
  });

  it("accepts a page of projections in one store update", () => {
    let updates = 0;
    const unsubscribe = useMetadataProjectionStore.subscribe(() => { updates += 1; });
    acceptMetadataProjections([
      projection(2, 5),
      { ...projection(1, 1), path: "C:\\photos\\two.jpg" },
      projection(1, 1),
    ]);
    unsubscribe();

    expect(updates).toBe(1);
    expect(useMetadataProjectionStore.getState().records[asset.path].rating).toBe(5);
    expect(useMetadataProjectionStore.getState().records["C:\\photos\\two.jpg"].rating).toBe(1);
  });

  it("treats an explicit missing value as authoritative", () => {
    acceptMetadataProjection(projection(1));
    const current = useMetadataProjectionStore.getState().records[asset.path];

    expect(projectAssetMetadata({ ...asset, rating: 4 }, current).rating).toBeUndefined();
    expect(projectAssetMetadata({ ...asset, pickLabel: "rejected" }, current).pickLabel).toBeUndefined();
  });

  it("applies successful assignment and clear patches to the display mirror", () => {
    acceptMetadataProjection(projection(1, 4));

    applyMetadataProjectionPatch([asset.path], { colorLabel: "Purple", pickLabel: "pending" });
    let current = useMetadataProjectionStore.getState().records[asset.path];
    expect(current.colorLabel).toBe("Purple");
    expect(current.pickLabel).toBe("pending");
    expect(current.rating).toBe(4);

    applyMetadataProjectionPatch([asset.path], { colorLabel: null, pickLabel: null });
    current = useMetadataProjectionStore.getState().records[asset.path];
    expect(current.colorLabel).toBeUndefined();
    expect(current.pickLabel).toBeUndefined();
    expect(current.rating).toBe(4);
  });

  it("drops display mirrors for an explicitly refreshed directory", () => {
    acceptMetadataProjection(projection(1, 4));
    invalidateMetadataDirectory("C:\\photos");

    expect(useMetadataProjectionStore.getState().records).toEqual({});
  });

  it("drops only a deleted asset's display mirror", () => {
    acceptMetadataProjection(projection(1, 4));
    acceptMetadataProjection({ ...projection(1, 2), path: "C:\\photos\\two.jpg" });
    invalidateMetadataAsset(asset.path);

    expect(useMetadataProjectionStore.getState().records[asset.path]).toBeUndefined();
    expect(useMetadataProjectionStore.getState().records["C:\\photos\\two.jpg"]).toBeDefined();
  });
});

describe("visible metadata requests", () => {
  const other = "C:\\other\\two.jpg";
  function pendingBatch() {
    let resolve!: (rows: MetadataProjection[]) => void;
    let reject!: (error: Error) => void;
    const promise = new Promise<MetadataProjection[]>((done, fail) => {
      resolve = done;
      reject = fail;
    });
    return { promise, resolve, reject };
  }
  const stops: Array<() => void> = [];
  const observe = (read: (paths: string[]) => Promise<MetadataProjection[]>, ...paths: string[]) => {
    const stop = observeVisibleMetadata(new Map(paths.map(path => [path, "same"])), read);
    stops.push(stop);
    return stop;
  };
  afterEach(() => {
    for (const stop of stops.splice(0)) stop();
    useMetadataProjectionStore.setState({ records: {} });
  });

  it("submits new paths immediately and checks XMP again after the first request settles", async () => {
    const pending = pendingBatch();
    const read = vi.fn(async (paths: string[]) => paths.map(path => ({ ...projection(2, 4), path })))
      .mockReturnValueOnce(pending.promise);
    observe(read, asset.path);
    observe(read, asset.path, other);
    expect(read.mock.calls).toEqual([[[asset.path], "visible"], [[other], "visible"]]);
    pending.resolve([projection(1, 2)]);
    await pending.promise;
    expect(useMetadataProjectionStore.getState().records[asset.path].rating).toBe(2);
    observe(read, asset.path);
    await Promise.resolve();
    expect(read).toHaveBeenCalledTimes(3);
    expect(useMetadataProjectionStore.getState().records[asset.path].rating).toBe(4);
  });

  it("does not let a replaced file finish or release the new request at the same path", async () => {
    const old = pendingBatch();
    const next = pendingBatch();
    const read = vi.fn().mockReturnValueOnce(old.promise).mockReturnValueOnce(next.promise);
    observe(read, asset.path)();
    const replacement = new Map([[asset.path, "replacement"]]);
    stops.push(observeVisibleMetadata(replacement, read));
    old.resolve([projection(7, 1)]);
    await old.promise;
    expect(useMetadataProjectionStore.getState().records[asset.path]).toBeUndefined();
    stops.push(observeVisibleMetadata(replacement, read));
    expect(read).toHaveBeenCalledTimes(2);
    next.resolve([projection(8, 4)]);
    await next.promise;
    expect(useMetadataProjectionStore.getState().records[asset.path].rating).toBe(4);
  });

  it("refreshes only the affected visible directory and fences replies from before refresh or deletion", async () => {
    const old = pendingBatch();
    const next = pendingBatch();
    const read = vi.fn().mockReturnValueOnce(old.promise).mockReturnValueOnce(next.promise);
    observe(read, asset.path, other);
    invalidateMetadataDirectory("C:\\PHOTOS\\");
    expect(read).toHaveBeenLastCalledWith([asset.path], "visible");
    old.resolve([projection(8, 1), { ...projection(7, 4), path: other }]);
    await old.promise;
    observe(read, asset.path);
    expect(read).toHaveBeenCalledTimes(2);
    invalidateMetadataAsset(asset.path);
    next.resolve([projection(9, 4)]);
    await next.promise;
    expect(Object.keys(useMetadataProjectionStore.getState().records)).toEqual([other]);
  });

  it("replays only still-visible shared demand on batch failure and stops on a second failure", async () => {
    const old = pendingBatch();
    const read = vi.fn().mockReturnValueOnce(old.promise).mockRejectedValue(new Error("gone"));
    const stop = observe(read, asset.path, other);
    observe(read, other)();
    observe(read, asset.path);
    stop();
    old.reject(new Error("removed"));
    await old.promise.catch(() => undefined);
    expect(read.mock.calls).toEqual([[[asset.path, other], "visible"], [[asset.path], "visible"]]);
  });
});
