export type Rect = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

export function intersect(a: Rect, b: Rect) {
  const left = Math.max(a.left, b.left), top = Math.max(a.top, b.top);
  const right = Math.min(a.right, b.right), bottom = Math.min(a.bottom, b.bottom);
  return left < right && top < bottom ? { left, top, right, bottom } : undefined;
}

// Subtract actual draws, including clipped edge tiles. An overlap must never
// compensate for a missing strip elsewhere in the viewport.
export function tileCompletingCoverage<T extends Rect>(target: Rect, tiles: readonly T[]): T | undefined {
  let gaps = [target];
  for (const tile of tiles) {
    const remaining: Rect[] = [];
    for (const gap of gaps) {
      const hit = intersect(gap, tile);
      if (!hit) {
        remaining.push(gap);
        continue;
      }
      if (gap.top < hit.top) remaining.push({ ...gap, bottom: hit.top });
      if (gap.bottom > hit.bottom) remaining.push({ ...gap, top: hit.bottom });
      if (gap.left < hit.left) remaining.push({ ...hit, left: gap.left, right: hit.left });
      if (gap.right > hit.right) remaining.push({ ...hit, left: hit.right, right: gap.right });
    }
    if (!remaining.length) return tile;
    gaps = remaining;
  }
}

export function covered(target: Rect, tiles: readonly Rect[]) {
  return tileCompletingCoverage(target, tiles) !== undefined;
}
