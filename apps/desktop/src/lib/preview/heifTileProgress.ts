import type { HeifTileReady } from "@/types";
import { covered, type Rect } from "./tileCoverage";

type TileIdentity = Pick<HeifTileReady, "x" | "y">;

export interface HeifTileProgressSnapshot {
  expected: number;
  received: number;
  settled: number;
  drawn: number;
  failed: number;
  allSettled: boolean;
}

function tileKey(tile: TileIdentity) {
  return `${tile.x}:${tile.y}`;
}

export function expectedHeifTiles(width: number, height: number, tileSize: number) {
  if (width <= 0 || height <= 0 || tileSize <= 0) return 0;
  return Math.ceil(width / tileSize) * Math.ceil(height / tileSize);
}

/** Keeps high-frequency HEIF tile accounting outside React state. */
export class HeifTileProgressTracker {
  private readonly received = new Set<string>();
  private readonly settled = new Set<string>();
  private readonly drawn: Rect[] = [];
  private failed = 0;

  constructor(public expected: number) {}

  finishReceiving() {
    // The decoder may have switched layouts. Count pending work here and
    // prove the actual coverage separately at presentation time.
    this.expected = this.received.size;
    return this.snapshot();
  }

  covers({ width, height }: Pick<HeifTileReady, "width" | "height">) {
    if (this.failed || this.drawn.length !== this.expected) return false;
    // Row order keeps at most two gaps open for the usual rectangular grid.
    this.drawn.sort((a, b) => a.top - b.top || a.left - b.left);
    return covered({ left: 0, top: 0, right: width, bottom: height }, this.drawn);
  }

  receive(tile: TileIdentity) {
    const before = this.received.size;
    this.received.add(tileKey(tile));
    return {
      accepted: this.received.size !== before,
      first: before === 0 && this.received.size === 1,
      snapshot: this.snapshot(),
    };
  }

  settle(tile: Pick<HeifTileReady, "x" | "y" | "width" | "height">, success: boolean) {
    const key = tileKey(tile);
    if (!this.received.has(key) || this.settled.has(key)) {
      return { accepted: false, firstDrawn: false, snapshot: this.snapshot() };
    }
    this.settled.add(key);
    if (success) {
      const { x, y, width, height } = tile;
      this.drawn.push({ left: x, top: y, right: x + width, bottom: y + height });
    } else this.failed += 1;
    return {
      accepted: true,
      firstDrawn: success && this.drawn.length === 1,
      snapshot: this.snapshot(),
    };
  }

  snapshot(): HeifTileProgressSnapshot {
    return {
      expected: this.expected,
      received: this.received.size,
      settled: this.settled.size,
      drawn: this.drawn.length,
      failed: this.failed,
      allSettled: this.settled.size === this.expected,
    };
  }
}
