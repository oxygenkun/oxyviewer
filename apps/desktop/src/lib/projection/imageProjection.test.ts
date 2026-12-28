import { beforeEach, describe, expect, it, vi } from "vitest";
import { isBrowserImageReady, markBrowserImageReady } from "@/lib/cache/browserImageCache";
import type { ImageProjection } from "@/types";
import {
  acceptImageProjection,
  clearImageProjections,
  getImageProjection,
  invalidateImageAsset,
  invalidateImageDirectory,
  invalidateImageProjection,
  subscribeImagePath,
} from "./imageProjection";

const releases = vi.hoisted(() => vi.fn());
vi.mock("@/lib/cache/mediaResourceLease", () => ({ releaseUnretainedMediaResource: releases }));

const projection = (stateRevision: number): ImageProjection => ({
  path: "C:\\photos\\one.HIF",
  sourceRevision: "source-1",
  stateRevision,
  validAt: stateRevision,
  status: "loading",
  level: "thumbnail",
});

describe("image projection mirror", () => {
  beforeEach(() => clearImageProjections());

  it("only notifies affected paths and preserves earlier immutable snapshots", () => {
    const { path } = projection(1);
    const one = vi.fn();
    const other = vi.fn();
    const stop = subscribeImagePath(path, one);
    const stopOther = subscribeImagePath("other", other);
    try {
      acceptImageProjection(projection(1));
      const snapshot = getImageProjection(path, "thumbnail");
      for (let i = 0; i < 1100; i++) acceptImageProjection({ ...projection(1), path: String(i) });
      expect(one).toHaveBeenCalledOnce();
      acceptImageProjection({ ...projection(2), level: "full" });
      expect(getImageProjection(path, "thumbnail")).toBe(snapshot);
      acceptImageProjection(projection(3));
      acceptImageProjection(projection(2));
      expect(one).toHaveBeenCalledTimes(3);
      expect(snapshot?.stateRevision).toBe(1);
      expect(getImageProjection(path, "thumbnail")?.stateRevision).toBe(3);
      invalidateImageAsset(path);
      expect(one).toHaveBeenCalledTimes(4);
      expect(other).not.toHaveBeenCalled();
      stop();
      clearImageProjections();
      expect(one).toHaveBeenCalledTimes(4);
      expect(other).toHaveBeenCalledOnce();
    } finally {
      stop();
      stopOther();
    }
  });

  it("retires RAW full results without clearing thumbnail or decoded-image retention", () => {
    clearImageProjections();
    const raw = { ...projection(1), path: "C:\\photos\\a.arw", level: "full" as const };
    acceptImageProjection(raw);
    acceptImageProjection({ ...raw, level: "thumbnail" });
    acceptImageProjection({ ...raw, path: "C:\\photos\\b.arw" });
    markBrowserImageReady("retained-full.jpg", { width: 100, height: 60 });
    invalidateImageProjection(raw.path, "full");
    expect(getImageProjection(raw.path, "full")).toBeUndefined();
    expect(getImageProjection(raw.path, "thumbnail")).toBeDefined();
    expect(getImageProjection("C:\\photos\\b.arw", "full")).toBeDefined();
    expect(isBrowserImageReady("retained-full.jpg")).toBe(true);
    expect(acceptImageProjection({ ...raw, stateRevision: 2 })).toBe(false);
    expect(acceptImageProjection({ ...raw, stateRevision: 3, sourceRevision: "retry" })).toBe(true);
    clearImageProjections();
  });
  it("keeps decoded immutable resources through persistence updates", () => {
    clearImageProjections();
    const ready: ImageProjection = { ...projection(1), status: "ready",
      result: { path: "one.jpg", width: 1, height: 1, kind: "decoded", renderLevel: "thumbnail",
        resource: { resourceId: "same", url: "oxy-media://localhost/resource/same", mediaType: "image/jpeg" } } };
    acceptImageProjection(ready);
    const url = getImageProjection(ready.path, ready.level)!.result!.url;
    markBrowserImageReady(url, { width: 1, height: 1 });
    acceptImageProjection({ ...ready, stateRevision: 2 });
    expect(isBrowserImageReady(url)).toBe(true);
    acceptImageProjection({ ...ready, stateRevision: 3, sourceRevision: "changed" });
    expect(isBrowserImageReady(url)).toBe(false);
  });

  it("accepts only increasing Rust state revisions", () => {
    acceptImageProjection(projection(2));
    acceptImageProjection(projection(1));

    expect(getImageProjection(projection(1).path, "thumbnail")?.stateRevision).toBe(2);
  });

  it("releases descriptors rejected by the revision fence, but accepts duplicate delivery", () => {
    const withResource = (revision: number, id: string): ImageProjection => ({
      ...projection(revision), status: "ready",
      result: { path: "one.jpg", width: 1, height: 1, kind: "decoded", renderLevel: "thumbnail",
        resource: { resourceId: id, url: `oxy-media://localhost/resource/${id}`, mediaType: "image/jpeg" } },
    });
    releases.mockClear();
    expect(acceptImageProjection(withResource(2, "current"))).toBe(true);
    expect(acceptImageProjection(withResource(1, "late"))).toBe(false);
    expect(releases).toHaveBeenCalledWith("late");
    expect(acceptImageProjection(withResource(2, "current"))).toBe(true);
    expect(releases).not.toHaveBeenCalledWith("current");
    expect(acceptImageProjection(withResource(3, "restored"))).toBe(true);
    expect(getImageProjection(projection(1).path, "thumbnail")
      ?.result?.resource?.resourceId).toBe("restored");
  });

  it("drops display mirrors for an explicitly refreshed directory", () => {
    acceptImageProjection(projection(1));
    invalidateImageDirectory("C:\\photos");

    expect(getImageProjection(projection(1).path, "thumbnail")).toBeUndefined();
  });

  it("drops only the removed asset's mirrors", () => {
    acceptImageProjection(projection(1));
    acceptImageProjection({ ...projection(1), path: "C:\\photos\\two.HIF" });
    invalidateImageAsset(projection(1).path);

    expect(getImageProjection(projection(1).path, "thumbnail")).toBeUndefined();
    expect(getImageProjection("C:\\photos\\two.HIF", "thumbnail")).toBeDefined();
  });

  it("drops all artifact mirrors when the preview cache is cleared", () => {
    acceptImageProjection(projection(1));
    clearImageProjections();

    expect(getImageProjection(projection(1).path, "thumbnail")).toBeUndefined();
  });
});
