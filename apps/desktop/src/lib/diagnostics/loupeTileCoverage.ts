import type { HeifTileReady } from "@/types";
import { covered, intersect, type Rect } from "@/lib/preview/tileCoverage";

// Canvas identity scopes the measurements to the presentation, including a
// retained canvas reattached on return. Never retain tiles, resources or pixels.
const draws = new WeakMap<HTMLCanvasElement, Rect[]>();

/** Both zoom and cached navigation need a drawable, even after a retained hit. */
export function visibleHeifLayer(render: HTMLElement) {
  const layers = render.querySelectorAll<HTMLCanvasElement | HTMLImageElement>(".loupe__heif-canvas");
  for (let i = layers.length - 1; i >= 0; i--) {
    const layer = layers[i];
    if (layer.style.visibility !== "hidden"
      && (layer instanceof HTMLCanvasElement ? layer.width : layer.naturalWidth)) return layer;
  }
}

export function trackLoupeTiles(canvas: HTMLCanvasElement) {
  const tiles: Rect[] = [];
  draws.set(canvas, tiles);
  return ({ x, y, width, height }: Pick<HeifTileReady, "x" | "y" | "width" | "height">) => {
    tiles.push({ left: x, right: x + width, top: y, bottom: y + height });
  };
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
