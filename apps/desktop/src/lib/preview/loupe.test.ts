import { describe, expect, it } from "vitest";
import {
  clampPan,
  clampZoom,
  filmstripItemWidth,
  filmstripWindow,
  fitSize,
  getNavigatorViewport,
  MAX_PIXEL_ZOOM_PERCENT,
  nextCycleZoom,
  orderVisibleFilmstripItems,
  panByNavigatorDelta,
  panFromNavigatorPoint,
  pixelZoomPercent,
  pixelView,
  resolveLoupeSourceSize,
  resolveLoupeView,
  shouldFetchFilmstripPage,
  zoomAtPoint,
  zoomForPixelPercent,
} from "./loupe";

const stage = { width: 800, height: 600 };
const image = { width: 700, height: 500 };

describe("loupe geometry", () => {
  it("reserves the full filmstrip width for unloaded assets", () => {
    expect(filmstripItemWidth(116)).toBe(129);
    expect(filmstripItemWidth(180)).toBe(209);
    expect(filmstripItemWidth(300)).toBe(359);
    expect(filmstripItemWidth(116, "portrait")).toBe(70);
    expect(filmstripItemWidth(180, "portrait")).toBe(114);
    expect(filmstripItemWidth(300, "portrait")).toBe(195);
  });

  it("shares the current sparse page without looking up earlier filmstrip positions", () => {
    const seen: number[] = [];
    const items = [{ index: 99997 }, { index: 99998 }, { index: 99999 }];
    const { slots, byId } = filmstripWindow(items, index => {
      seen.push(index);
      return index === 99998 ? undefined : { id: String(index), version: 1 };
    });
    expect(slots[1]).toEqual({ item: items[1], asset: undefined });
    expect(byId.get("99999")).toBe(slots[2].asset);
    expect(seen).toEqual([99997, 99998, 99999]);
    const changed = filmstripWindow(items, index => ({ id: String(index), version: 2 }));
    expect(changed.byId.get("99999")?.version).toBe(2);
  });

  it("prioritizes visible filmstrip items from the viewport center", () => {
    expect(orderVisibleFilmstripItems([
      { id: "off-left", start: -120, end: -20 },
      { id: "left", start: 0, end: 80 },
      { id: "center", start: 90, end: 170 },
      { id: "right", start: 180, end: 260 },
      { id: "off-right", start: 270, end: 350 },
    ], 0, 260)).toEqual(["center", "left", "right"]);
  });

  it("loads sequential pages until they cover a jumped virtual viewport", () => {
    expect(shouldFetchFilmstripPage(510, 250, true, false)).toBe(true);
    expect(shouldFetchFilmstripPage(510, 500, true, false)).toBe(true);
    expect(shouldFetchFilmstripPage(510, 750, true, false)).toBe(false);
    expect(shouldFetchFilmstripPage(510, 500, true, true)).toBe(false);
    expect(shouldFetchFilmstripPage(510, 500, false, false)).toBe(false);
  });

  it("uses HEIF full-resolution dimensions instead of the 512 px placeholder", () => {
    expect(resolveLoupeSourceSize(
      "heif",
      { width: 512, height: 341 },
      { width: 7_008, height: 4_672 },
      undefined,
      { width: 3, height: 2 },
    )).toEqual({ width: 7_008, height: 4_672 });
  });

  it("anchors the pixel-zoom scale to the file dimensions, not the displayed raster", () => {
    const thumbnail = { width: 512, height: 341 };
    const metadata = { width: 8_192, height: 5_464 };
    // Even a large intermediate camera JPEG can precede full development.
    expect(resolveLoupeSourceSize(
      "raw", thumbnail, undefined, metadata, { width: 3, height: 2 },
    )).toEqual(metadata);
    expect(resolveLoupeSourceSize(
      "raw", { width: 8_192, height: 5_464 }, undefined, { width: 8_256, height: 5_504 }, { width: 3, height: 2 },
    )).toEqual({ width: 8_256, height: 5_504 });
  });

  it.each([
    { width: 4_672, height: 7_008 },
    { width: 7_008, height: 4_672 },
  ])("uses the finished Sony ARW frame for pixel zoom ($width × $height)", (frame) => {
    const padded = { width: 7_168, height: 5_120 };
    const source = resolveLoupeSourceSize("raw", frame, frame, padded, { width: 3, height: 2 });
    expect(source).toEqual(frame);
    const fitted = fitSize(stage, frame);
    for (const percent of [50, 100, 400]) {
      const zoom = zoomForPixelPercent(fitted, source, percent);
      expect(fitted.width * zoom).toBeCloseTo(frame.width * percent / 100);
      expect(fitted.height * zoom).toBeCloseTo(frame.height * percent / 100);
    }
  });

  it("rotates stored metadata to match the on-screen orientation", () => {
    expect(resolveLoupeSourceSize(
      "jpeg", { width: 341, height: 512 }, undefined, { width: 6_000, height: 4_000 }, { width: 3, height: 2 },
    )).toEqual({ width: 4_000, height: 6_000 });
  });

  it("falls back to the displayed raster when file dimensions are unknown", () => {
    const thumbnail = { width: 512, height: 341 };
    expect(resolveLoupeSourceSize(
      "raw", thumbnail, undefined, undefined, { width: 3, height: 2 },
    )).toEqual(thumbnail);
  });

  it("uses file dimensions before anything is displayed", () => {
    expect(resolveLoupeSourceSize(
      "raw", undefined, undefined, { width: 8_192, height: 5_464 }, { width: 3, height: 2 },
    )).toEqual({ width: 8_192, height: 5_464 });
  });

  it("keeps the HEIF scale on real pixels and matches metadata to the display orientation", () => {
    const placeholder = { width: 341, height: 512 };
    // The tile canvas full size wins over everything.
    expect(resolveLoupeSourceSize(
      "heif", placeholder, { width: 4_000, height: 6_000 }, { width: 6_000, height: 4_000 }, { width: 3, height: 2 },
    )).toEqual({ width: 4_000, height: 6_000 });
    // Without geometry or full pixels, pre-rotation container metadata follows
    // the portrait placeholder instead of redefining the scale landscape-side.
    expect(resolveLoupeSourceSize(
      "heif", placeholder, undefined, { width: 6_000, height: 4_000 }, { width: 3, height: 2 },
    )).toEqual({ width: 4_000, height: 6_000 });
  });

  it("fits landscape and portrait images without changing their aspect ratio", () => {
    expect(fitSize({ width: 800, height: 600 }, { width: 1_600, height: 900 }))
      .toEqual({ width: 800, height: 450 });
    expect(fitSize({ width: 800, height: 600 }, { width: 900, height: 1_600 }))
      .toEqual({ width: 337.5, height: 600 });
  });

  it("reports zoom as displayed pixels relative to source pixels", () => {
    expect(pixelZoomPercent({ width: 1_000, height: 667 }, { width: 6_000, height: 4_000 }, 3))
      .toBe(50);
  });

  it("converts an exact displayed-pixel percentage to zoom and clamps it", () => {
    const fitted = { width: 1_000, height: 667 };
    const source = { width: 6_000, height: 4_000 };
    const maxZoom = zoomForPixelPercent(fitted, source, MAX_PIXEL_ZOOM_PERCENT);

    expect(zoomForPixelPercent(fitted, source, 125)).toBe(7.5);
    expect(clampZoom(zoomForPixelPercent(fitted, source, 500), maxZoom)).toBe(24);
    expect(clampZoom(2, 0.5)).toBe(1);
  });

  it("cycles fit → 20% → 100% → fit", () => {
    const fitted = { width: 1_000, height: 667 };
    const source = { width: 6_000, height: 4_000 };
    const maxZoom = zoomForPixelPercent(fitted, source, MAX_PIXEL_ZOOM_PERCENT);

    const twenty = zoomForPixelPercent(fitted, source, 20);
    const hundred = zoomForPixelPercent(fitted, source, 100);
    expect(nextCycleZoom(1, fitted, source, maxZoom)).toBe(twenty);
    expect(nextCycleZoom(twenty, fitted, source, maxZoom)).toBe(hundred);
    expect(nextCycleZoom(hundred, fitted, source, maxZoom)).toBe(1);
  });

  it("resumes the cycle from a manual zoom level", () => {
    const fitted = { width: 1_000, height: 667 };
    const source = { width: 6_000, height: 4_000 };
    const maxZoom = zoomForPixelPercent(fitted, source, MAX_PIXEL_ZOOM_PERCENT);

    expect(nextCycleZoom(3, fitted, source, maxZoom))
      .toBe(zoomForPixelPercent(fitted, source, 100));
    expect(nextCycleZoom(maxZoom, fitted, source, maxZoom)).toBe(1);
  });

  it("skips cycle steps that would not magnify a small source", () => {
    const fitted = { width: 1_000, height: 667 };
    const source = { width: 900, height: 600 };
    const maxZoom = zoomForPixelPercent(fitted, source, MAX_PIXEL_ZOOM_PERCENT);

    expect(nextCycleZoom(1, fitted, source, maxZoom)).toBe(1);
  });

  it("clamps panning to the visible image bounds", () => {
    expect(clampPan({ x: 999, y: -999 }, 2, stage, image)).toEqual({ x: 300, y: -200 });
    expect(clampPan({ x: 80, y: 80 }, 1, stage, image)).toEqual({ x: 0, y: 0 });
  });

  it("keeps the point below the cursor fixed while zooming", () => {
    expect(zoomAtPoint(1, 2, { x: 0, y: 0 }, { x: 100, y: 50 }, stage, image))
      .toEqual({ x: -100, y: -50 });
  });

  it("maps pan offsets to the navigator viewport and back", () => {
    const offset = panFromNavigatorPoint({ x: 0.25, y: 0.25 }, 2, stage, image);
    expect(offset).toEqual({ x: 300, y: 200 });
    expect(getNavigatorViewport(2, offset, stage, image)).toEqual({
      left: 0,
      top: 0,
      width: 800 / 1_400,
      height: 0.6,
    });
  });

  it("drags the navigator incrementally and discards movement into a boundary", () => {
    const navigator = { width: 140, height: 100 };
    const atRightEdge = { x: -300, y: 0 };

    expect(panByNavigatorDelta(atRightEdge, { x: 20, y: 0 }, 2, stage, image, navigator))
      .toEqual(atRightEdge);
    expect(panByNavigatorDelta(atRightEdge, { x: -10, y: 0 }, 2, stage, image, navigator))
      .toEqual({ x: -200, y: 0 });
  });
});

describe("relative zoom during preview replacement", () => {
  const preview = { width: 512, height: 341 };
  const full = { width: 7008, height: 4672 };
  const view = { zoom: 12, offset: { x: 770, y: -1100 }, anchor: { x: -70, y: 100 } };

  it("records only displayed pixels and keeps the point on both axes after a resize", () => {
    const fitted = fitSize(stage, preview);
    expect(resolveLoupeView(view, stage, fitted, full)).toBe(view);
    const initial = resolveLoupeView(view, stage, fitted, full, { content: stage, display: preview, full: false });
    const content = { width: 700, height: 500 };
    const resized = fitSize(content, preview);
    expect(resolveLoupeView(initial, stage, resized, full, { content, display: preview, full: false })).toBe(initial);
    const final = fitSize(content, full);
    const frame = { content, display: full, full: true };
    const next = resolveLoupeView(initial, stage, final, full, frame);
    expect(next.offset.x).toBeCloseTo(view.offset.x);
    expect((next.offset.y - 100) / final.height).toBeCloseTo((view.offset.y - 100) / resized.height);
    expect(resolveLoupeView(next, stage, final, full, frame)).toBe(next);
  });

  it.each([{ width: 4672, height: 7008 }, { width: 7008, height: 3942 }])(
    "does not infer a mapping across a rotation or crop to $width × $height", display => {
      const frame = { content: stage, display, full: true };
      const next = resolveLoupeView({ ...view, preview }, stage, fitSize(stage, display), display, frame);
      expect(next.offset).toEqual(view.offset);
      expect(next.preview).toBeUndefined();
    },
  );

  it("uses the final pixel ceiling before mapping and clamping a handoff", () => {
    const frame = { content: stage, display: full, full: true };
    const oldFit = fitSize(stage, preview);
    const fitted = fitSize(stage, full);
    const previous = { ...view, preview, zoom: 36, offset: { x: 14_000, y: -3500 } };
    const next = resolveLoupeView(previous, stage, fitted, full, frame);
    expect(next.zoom * fitted.width).toBeCloseTo(4 * full.width);
    expect(next.offset.x * 2 + stage.width).toBeCloseTo(4 * full.width);
    expect((next.offset.y - 100) / (next.zoom * fitted.height))
      .toBeCloseTo((previous.offset.y - 100) / (previous.zoom * oldFit.height));
  });
});

describe("explicit pixel zoom", () => {
  const fit = { zoom: 1, offset: { x: 0, y: 0 } };
  it.each([73, 100, 200])("keeps both edges flush with a fractional fit at %i%%", percent => {
    const source = { width: 4672, height: 7008 };
    const bounds = { width: 574, height: 648 };
    const fitted = fitSize({ width: 486, height: 592 }, source);
    const view = pixelView(fit, percent, fitted, source);
    for (const sign of [-1, 1]) {
      const panned = { ...view, offset: { x: sign * 10000, y: sign * 10000 } };
      const edge = resolveLoupeView(panned, bounds, fitted, source);
      expect(edge.offset.x * sign * 2 + bounds.width).toBeCloseTo(source.width * percent / 100);
      expect(edge.offset.y * sign * 2 + bounds.height).toBeCloseTo(source.height * percent / 100);
      expect(resolveLoupeView(edge, bounds, fitted, source)).toBe(edge);
      const wider = { ...bounds, width: 900 };
      const resized = resolveLoupeView(edge, wider, fitted, source);
      expect(resized.offset.x * sign * 2 + wider.width).toBeCloseTo(source.width * percent / 100);
      expect(resized.offset.y).toBe(edge.offset.y);
    }
  });

  it.each([73, 100, 200])("keeps %i%% through layout, placeholder and RAW crop", percent => {
    const sensor = { width: 4679, height: 7018 };
    const source = { width: 4672, height: 7008 };
    const fitted = fitSize(stage, source);
    const pending = pixelView(fit, percent, { width: 0, height: 0 }, { width: 3, height: 2 });
    const interim = pixelView(pending, percent, fitted, sensor);
    const final = pixelView(interim, percent, fitted, source);
    expect(fitted.width * final.zoom).toBeCloseTo(source.width * percent / 100);
    expect(fitted.height * final.zoom).toBeCloseTo(source.height * percent / 100);
    expect(pixelView(final, percent, fitted, source)).toBe(final);
  });

  it("preserves an early Actual and wheel target from RAW sensor metadata to the visible crop", () => {
    const sensor = { width: 7968, height: 5320 };
    const crop = { width: 7952, height: 5304 };
    const preview = { width: 1616, height: 1080 };
    const offset = { x: -100, y: -50 };
    const pending = { zoom: 2, offset, anchor: { x: 100, y: 50 },
      pendingPixels: { percent: 100, factor: 2, offset } };
    const interim = resolveLoupeView(pending, stage, fitSize(stage, preview), sensor,
      { content: stage, display: preview, full: false });
    const fitted = fitSize(stage, crop);
    const final = resolveLoupeView(interim, stage, fitted, crop, { content: stage, display: crop, full: true });
    expect(fitted.width * final.zoom).toBeCloseTo(15904);
    expect(fitted.height * final.zoom).toBeCloseTo(10608);
    expect(final.offset.x).toBeCloseTo(offset.x * crop.width / sensor.width);
    expect(resolveLoupeView(final, stage, fitted, crop)).toBe(final);
  });

  it("keeps a panned center at the same relative location after an orientation change", () => {
    const source = { width: 6000, height: 4000 };
    const old = pixelView(fit, 100, fitSize(stage, source), source);
    const portrait = { width: 4000, height: 6000 };
    const next = pixelView({ ...old, offset: { x: 600, y: -400 } }, 100, fitSize(stage, portrait), portrait);
    expect(next.offset.x).toBeCloseTo(400);
    expect(next.offset.y).toBeCloseTo(-600);
  });
});
