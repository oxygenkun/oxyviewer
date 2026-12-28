import type { HeifTileReady } from "@/types";

type Rect = Pick<DOMRect, "left" | "right" | "top" | "bottom">;

// Canvas identity scopes the measurements to the presentation, including a
// retained canvas reattached on return. Never retain tiles, resources or pixels.
const draws = new WeakMap<HTMLCanvasElement, Rect[]>();

export function trackLoupeTiles(canvas: HTMLCanvasElement) {
  const tiles: Rect[] = [];
  draws.set(canvas, tiles);
  return ({ x, y, width, height }: Pick<HeifTileReady, "x" | "y" | "width" | "height">) => {
    tiles.push({ left: x, right: x + width, top: y, bottom: y + height });
  };
}

function intersect(a: Rect, b: Rect) {
  const left = Math.max(a.left, b.left), top = Math.max(a.top, b.top);
  const right = Math.min(a.right, b.right), bottom = Math.min(a.bottom, b.bottom);
  return left < right && top < bottom ? { left, top, right, bottom } : undefined;
}

// Subtract actual draws, including clipped edge tiles. An overlap must never
// compensate for a missing strip elsewhere in the viewport.
function covered(target: Rect, tiles: Rect[]) {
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
    if (!remaining.length) return true;
    gaps = remaining;
  }
  return false;
}

function focusSquare(x: number, y: number) {
  const radius = 128 / window.devicePixelRatio;
  return { left: x - radius, right: x + radius, top: y - radius, bottom: y + radius };
}

// The probe selects a new photo without panning. Before Actual the canvas
// can still be fitted, so test the target in native coordinates directly.
export function centerTilesReady(canvas: HTMLCanvasElement) {
  const tiles = draws.get(canvas);
  const { width, height } = canvas;
  const center = intersect({ left: 0, top: 0, right: width, bottom: height }, focusSquare(width / 2, height / 2));
  return !!tiles && !!center && canvas.style.visibility === "visible" && covered(center, tiles);
}

/** Actual uses the stage center. Convert 256 device pixels to CSS coordinates
 * before projecting the clipped targets onto the native canvas. */
export function loupeTileCoverage(canvas: HTMLCanvasElement, stage: HTMLElement) {
  const tiles = draws.get(canvas);
  if (!tiles?.length || canvas.style.visibility !== "visible") return;
  const box = canvas.getBoundingClientRect();
  if (Math.abs(box.width - canvas.width) > 1 || Math.abs(box.height - canvas.height) > 1) return;
  const bounds = stage.getBoundingClientRect();
  const visible = intersect(box, bounds);
  if (!visible) return;
  const x = bounds.left + bounds.width / 2, y = bounds.top + bounds.height / 2;
  const focus = intersect(visible, focusSquare(x, y));
  if (!focus) return;
  const project = (rect: Rect) => ({
    left: (rect.left - box.left) * canvas.width / box.width,
    right: (rect.right - box.left) * canvas.width / box.width,
    top: (rect.top - box.top) * canvas.height / box.height,
    bottom: (rect.bottom - box.top) * canvas.height / box.height,
  });
  const sharp = covered(project(focus), tiles);
  return { focus: sharp, visible: sharp && covered(project(visible), tiles) };
}
