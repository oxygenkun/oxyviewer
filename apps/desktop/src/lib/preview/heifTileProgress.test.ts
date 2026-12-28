import { describe, expect, it } from "vitest";
import { expectedHeifTiles, HeifTileProgressTracker } from "./heifTileProgress";

describe("HEIF tile progress", () => {
  it("computes edge tiles for non-divisible image dimensions", () => {
    expect(expectedHeifTiles(1_200, 800, 512)).toBe(6);
  });

  it("tracks first draw, failures, completion, and ignores duplicates", () => {
    const progress = new HeifTileProgressTracker(2);
    expect(progress.receive({ x: 0, y: 0 }).first).toBe(true);
    expect(progress.receive({ x: 0, y: 0 }).accepted).toBe(false);
    expect(progress.settle({ x: 0, y: 0, width: 512, height: 512 }, true).firstDrawn).toBe(true);

    progress.receive({ x: 512, y: 0 });
    const final = progress.settle({ x: 512, y: 0, width: 512, height: 512 }, false).snapshot;
    expect(final).toEqual({
      expected: 2,
      received: 2,
      settled: 2,
      drawn: 1,
      failed: 1,
      allSettled: true,
    });
  });

  it("accepts a fallback layout with fewer tiles only if their draws cover the canvas", () => {
    const progress = new HeifTileProgressTracker(35);
    const size = { width: 7008, height: 4672 };
    const tiles = [2336, 0].flatMap((y) => [3072, 0, 6144].map((x) => ({
      x, y, width: Math.min(3072, size.width - x), height: 2336,
    })));
    for (const tile of tiles) progress.receive(tile);
    expect(progress.finishReceiving()).toMatchObject({ expected: 6, allSettled: false });
    for (const tile of tiles) progress.settle(tile, true);
    expect(progress.covers(size)).toBe(true);
    expect(progress.covers({ ...size, width: size.width + 1 })).toBe(false);
  });

  it("rejects equally sized draws that overlap and leave a one-pixel gap", () => {
    const progress = new HeifTileProgressTracker(2);
    for (const x of [0, 511]) {
      const tile = { x, y: 0, width: 512, height: 512 };
      progress.receive(tile);
      progress.settle(tile, true);
    }
    expect(progress.finishReceiving().allSettled).toBe(true);
    expect(progress.covers({ width: 1024, height: 512 })).toBe(false);
  });
});
