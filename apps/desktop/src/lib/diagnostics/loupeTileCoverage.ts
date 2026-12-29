import type { HeifTileReady } from "@/types";
import { covered, intersect, tileCompletingCoverage, type Rect } from "@/lib/preview/tileCoverage";

// Canvas identity scopes the measurements to the presentation, including a
// retained canvas reattached on return. Never retain tiles, resources or pixels.
type TileDraw = Rect & { drawnAt: number };
const draws = new WeakMap<HTMLCanvasElement, { generation: number; tiles: TileDraw[] }>();

function project(canvas: HTMLCanvasElement, box: DOMRect, rect: Rect) {
  return {
    left: (rect.left - box.left) * canvas.width / box.width,
    right: (rect.right - box.left) * canvas.width / box.width,
    top: (rect.top - box.top) * canvas.height / box.height,
    bottom: (rect.bottom - box.top) * canvas.height / box.height,
  };
}

/** Both zoom and cached navigation need a drawable, even after a retained hit. */
export function visibleHeifLayer(render: HTMLElement, stage?: HTMLElement | null) {
  const layers = render.querySelectorAll<HTMLCanvasElement | HTMLImageElement>(".loupe__heif-canvas");
  for (let i = layers.length - 1; i >= 0; i--) {
    const layer = layers[i];
    if (layer.style.visibility === "hidden") continue;
    if (layer instanceof HTMLImageElement) {
      if (layer.naturalWidth) return layer;
      continue;
    }
    if (!layer.width || !layer.height) continue;
    // Concurrent fetches can expose a tile outside the clipped stage first.
    // The independent native base underneath can still supply the response.
    const tiles = draws.get(layer)?.tiles;
    if (tiles && stage) {
      const box = layer.getBoundingClientRect();
      const visible = intersect(box, stage.getBoundingClientRect());
      if (!visible) continue;
      const target = project(layer, box, visible);
      if (!tiles.some(tile => intersect(target, tile))) continue;
    }
    return layer;
  }
}

export function trackLoupeTiles(canvas: HTMLCanvasElement, generation: number) {
  const tiles: TileDraw[] = [];
  draws.set(canvas, { generation, tiles });
  return ({ x, y, width, height }: Pick<HeifTileReady, "x" | "y" | "width" | "height">, drawnAt: number) => {
    tiles.push({ left: x, right: x + width, top: y, bottom: y + height, drawnAt });
  };
}

function focusSquare(x: number, y: number) {
  const radius = 128 / window.devicePixelRatio;
  return { left: x - radius, right: x + radius, top: y - radius, bottom: y + radius };
}

// The probe selects a new photo without panning. Before Actual the canvas
// can still be fitted, so test the target in native coordinates directly.
export function centerTilesReady(canvas: HTMLCanvasElement) {
  const tiles = draws.get(canvas)?.tiles;
  const { width, height } = canvas;
  const center = intersect({ left: 0, top: 0, right: width, bottom: height }, focusSquare(width / 2, height / 2));
  return !!tiles && !!center && canvas.style.visibility === "visible" && covered(center, tiles);
}

/** Actual uses the stage center. Convert 256 device pixels to CSS coordinates
 * before projecting the clipped targets onto the native canvas. */
export function loupeTileCoverage(canvas: HTMLCanvasElement, stage: HTMLElement) {
  const session = draws.get(canvas);
  if (!session?.tiles.length || canvas.style.visibility !== "visible") return;
  const box = canvas.getBoundingClientRect();
  if (Math.abs(box.width - canvas.width) > 1 || Math.abs(box.height - canvas.height) > 1) return;
  const bounds = stage.getBoundingClientRect();
  const visible = intersect(box, bounds);
  if (!visible) return;
  const x = bounds.left + bounds.width / 2, y = bounds.top + bounds.height / 2;
  const focus = intersect(visible, focusSquare(x, y));
  if (!focus) return;
  const { generation, tiles } = session;
  const sharp = tileCompletingCoverage(project(canvas, box, focus), tiles);
  if (!sharp) return;
  const visibleAt = tileCompletingCoverage(project(canvas, box, visible), tiles)?.drawnAt;
  return { generation, focusAt: sharp.drawnAt, visibleAt };
}
