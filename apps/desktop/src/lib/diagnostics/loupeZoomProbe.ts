import { getBrowserImageStats } from "@/lib/cache/browserImageCache";
import { flushSync } from "react-dom";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";
import { wheelZoomRate } from "@/lib/preview/loupeInput";
import { getImageProjection } from "@/lib/projection/imageProjection";
import { validPreviewGeometry } from "@/lib/preview/previewGeometry";
import { centerTilesReady, loupeTileCoverage, visibleHeifLayer } from "./loupeTileCoverage";
import { checkLoupePan, pressLoupeKey } from "./loupePanProbe";
import { perfMark, trackZoomSelection } from "./perfProbe";

/** Real-WebView geometry regression, enabled only by the isolated perf harness. */
export async function runLoupeZoomProbe(assets: readonly AssetSummary[], signal: AbortSignal): Promise<void> {
  const asset = assets[0];
  if (asset?.kind !== "raw") throw new Error("Zoom probe requires a RAW fixture");
  useWorkspaceStore.getState().select(asset.id);
  useWorkspaceStore.getState().setView("loupe");
  const frame = () => new Promise<void>((resolve) => requestAnimationFrame(() => resolve()));
  const deadline = performance.now() + 30_000;
  let image: HTMLImageElement | null = null;
  while (performance.now() < deadline) {
    signal.throwIfAborted();
    image = document.querySelector<HTMLImageElement>(".loupe__render img:not(.thumbnail__pending-image)");
    if (image?.complete && image.naturalWidth > 1024
      && document.querySelector('.statusbar__preview [data-preview-state="fullReady"]')) break;
    await frame();
  }
  if (!image?.complete || image.naturalWidth <= 1024
    || !document.querySelector('.statusbar__preview [data-preview-state="fullReady"]')) {
    throw new Error("Full RAW image did not load");
  }
  const stage = document.querySelector<HTMLElement>(".loupe__stage")!;
  const render = document.querySelector<HTMLElement>(".loupe__render")!;
  for (const percent of [50, 73, 91, 100, 150, 200, 400]) {
    signal.throwIfAborted();
    const before = render.getBoundingClientRect();
    const targetWidth = image.naturalWidth * percent / 100;
    const bounds = stage.getBoundingClientRect();
    stage.dispatchEvent(new WheelEvent("wheel", {
      bubbles: true, cancelable: true, ctrlKey: true,
      clientX: bounds.x + bounds.width / 2, clientY: bounds.y + bounds.height / 2,
      deltaY: -Math.log(targetWidth / before.width)
        / wheelZoomRate(WheelEvent.DOM_DELTA_PIXEL, useWorkspaceStore.getState().loupeZoomSensitivity),
    }));
    await frame(); await frame();
    const box = image.getBoundingClientRect();
    const outer = render.getBoundingClientRect();
    const detail = { percent, width: box.width, height: box.height,
      renderWidth: outer.width, renderHeight: outer.height,
      naturalWidth: image.naturalWidth, naturalHeight: image.naturalHeight,
      objectFit: getComputedStyle(image).objectFit,
      styleWidth: render.style.width, styleHeight: render.style.height };
    perfMark("loupe:zoom-sample", detail);
    if (Math.abs(box.width - targetWidth) > 1
      || Math.abs(box.height - image.naturalHeight * percent / 100) > 1) {
      throw new Error(`Zoom geometry diverged: ${JSON.stringify(detail)}`);
    }
  }
  perfMark("resource:stress-complete", {
    mode: "loupe-zoom", assetName: asset.name,
  });
}

/** Replay a real Actual shortcut before waiting for metadata, a base or Full.
 * The displayed DOM and rAF are proxies. Tile coverage excludes the temporary HEIF base. */
export async function runEarlyZoomProbe(assets: readonly AssetSummary[], signal: AbortSignal,
  mode: "loupe-early" | "loupe-rapid" | "loupe-tour" | "loupe-pan", offset = 0) {
  const rapid = mode === "loupe-rapid" || mode === "loupe-tour";
  const pan = mode === "loupe-pan";
  const previousWheelZoom = useWorkspaceStore.getState().loupeWheelZoom;
  const previous = useWorkspaceStore.getState().inputConfig;
  const frame = () => new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
  const photos = assets.filter(asset => asset.kind !== "video").slice(0, rapid ? 100 : 30);
  if (!photos.length) throw new Error("Early zoom requires photos");
  const failures: number[] = [];
  // Opening the Loupe can already submit the first Full, before select().
  let stopTracking = trackZoomSelection(photos[0], offset + 1, signal);
  try {
    flushSync(() => useWorkspaceStore.setState({
      ...(!offset && { view: "loupe" as const }), ...(pan && { loupeWheelZoom: false }),
      inputConfig: { path: "", issues: [], bindings: [{
        scope: "loupe", commands: ["loupe.actual"], repeat: false,
        input: { key: "1", ctrl: false, alt: false, shift: false, meta: false },
      }, {
        scope: "loupe", commands: ["loupe.fit"], repeat: false,
        input: { key: "0", ctrl: false, alt: false, shift: false, meta: false },
      }] },
    }));
    for (const [index, asset] of photos.entries()) {
      signal.throwIfAborted();
      const selection = offset + index + 1;
      if (index) stopTracking = trackZoomSelection(asset, selection, signal);
      const selected = performance.now();
      perfMark("zoom:select", { selection, assetName: asset.name, ...(stopTracking && { tracksFullRequest: true }) });
      flushSync(() => {
        useWorkspaceStore.getState().select(asset.id);
        // Escape left the video selected in the grid. Reopening the loupe
        // before selecting the next photo would launch a second player.
        if (offset && index === 0) useWorkspaceStore.setState({ view: "loupe" });
      });
      const skip = rapid && selection < photos.length;
      const delay = skip ? (mode === "loupe-tour" ? 500 : 80) : rapid ? 0 : [0, 50, 150, 500][(selection - 1) % 4];
      if (delay) await new Promise(resolve => setTimeout(resolve, Math.max(0, delay - (performance.now() - selected))));
      signal.throwIfAborted();
      if (skip) continue;
      const render = document.querySelector<HTMLElement>(".loupe__render");
      if (!render || render.dataset.assetId !== asset.id) throw new Error("Wrong zoom selection");
      const heif = asset.kind === "heif";
      const stage = render.closest<HTMLElement>(".loupe__stage");
      const image = () => render.querySelector<HTMLImageElement>(
        "img:not(.thumbnail__pending-image):not(.loupe__heif-canvas)",
      );
      // A hidden, loading artifact or an empty session canvas is not a base.
      const initial = heif ? visibleHeifLayer(render, stage) : undefined;
      const base = !!(initial || image()?.naturalWidth);
      const fullReady = render.dataset.fullReady === "true" && base;
      const focusReady = fullReady || (initial instanceof HTMLCanvasElement && centerTilesReady(initial));
      const input = performance.now();
      perfMark("zoom:input", { selection, delay, browserImages: getBrowserImageStats(), inputMs: input - selected,
        fullReady, base, focusReady });
      const dispatch = performance.now();
      pressLoupeKey("1");
      const dispatchMs = performance.now() - dispatch;
      let frames = 0;
      let firstFrameMs = 0;
      let response = false;
      let focus = false;
      let visible = false;
      const markCoverage = (elapsed: number, tiles?: ReturnType<typeof loupeTileCoverage>) => {
        const source = tiles ? "tiles" : "full";
        if (!focus) perfMark("zoom:focus", { selection, elapsed, source,
          ...(tiles && { generation: tiles.generation, drawnAt: tiles.focusAt }) });
        focus = true;
        if (!visible && (!tiles || tiles.visibleAt !== undefined)) {
          perfMark("zoom:visible", { selection, elapsed, source,
            ...(tiles && { generation: tiles.generation, drawnAt: tiles.visibleAt }) });
          visible = true;
        }
      };
      while (true) {
        await frame();
        signal.throwIfAborted();
        if (!render.isConnected || render.dataset.assetId !== asset.id) throw new Error("Stale zoom target");
        const elapsed = performance.now() - input;
        frames++;
        if (frames === 1) firstFrameMs = elapsed;
        const actual = document.querySelector(".loupe__zoom-label")?.textContent?.trim() === "100%";
        const layer = heif ? visibleHeifLayer(render, actual && !response ? stage : null) : undefined;
        const drawable = !!(layer || image()?.naturalWidth);
        const full = render.dataset.fullReady === "true" && drawable;
        if (actual && !response && drawable) {
          response = true;
          perfMark("zoom:response", { selection, elapsed, dispatchMs, firstFrameMs, frames });
        }
        if (actual && !visible && stage && layer instanceof HTMLCanvasElement) {
          const coverage = loupeTileCoverage(layer, stage);
          if (coverage) markCoverage(elapsed, coverage);
        }
        if ((full && actual) || elapsed > 60_000) {
          const box = render.getBoundingClientRect();
          const final = heif ? undefined : image();
          // A camera crop can display a 4000px square from a 6000px JPEG.
          // Check the clipped frame and the underlying image independently.
          const projection = getImageProjection(asset.path, "full");
          const geometry = final && validPreviewGeometry(projection?.result?.geometry, {
            width: final.naturalWidth, height: final.naturalHeight,
          });
          const raster = layer ?? final;
          const target = geometry?.displaySize ?? (raster instanceof HTMLCanvasElement ? raster
            : { width: raster?.naturalWidth, height: raster?.naturalHeight });
          const near = (value: number, expected?: number) => !!expected && Math.abs(value - expected) <= 1;
          const frameBox = final?.closest(".thumbnail__content")?.getBoundingClientRect();
          const rasterBox = final?.getBoundingClientRect();
          const cropMatches = !geometry || (frameBox && rasterBox && final
            && near(frameBox.width, target.width) && near(frameBox.height, target.height)
            && near(rasterBox.width, final.naturalWidth * geometry.displaySize.width / geometry.contentRect.width)
            && near(rasterBox.height, final.naturalHeight * geometry.displaySize.height / geometry.contentRect.height));
          const correct = full && actual && cropMatches && near(box.width, target.width) && near(box.height, target.height);
          if (correct && !(layer instanceof HTMLCanvasElement)) markCoverage(elapsed);
          // An Interim can upgrade via the projection store alone. A reused
          // projection also identifies displayed pixels, not a new request.
          const fullValidAt = correct && final && projection?.status === "ready"
            && projection.result?.renderLevel === "full" && projection.result.satisfaction === "satisfied"
            && projection.result.url === (final.currentSrc || final.getAttribute("src")) ? projection.validAt : undefined;
          perfMark("zoom:viewport", { selection, elapsed, full, actual, browserImages: getBrowserImageStats(), width: box.width,
            ...(fullValidAt !== undefined && { fullValidAt }),
            naturalWidth: final?.naturalWidth, displayWidth: target.width, correct: !!correct && visible });
          if (!correct || !visible) failures.push(selection);
          else if (pan) {
            if (!stage) throw new Error("Missing Loupe stage");
            await checkLoupePan(render, stage, selection, signal);
          }
          break;
        }
      }
    }
    if (failures.length) throw new Error("Actual zoom failed for selections " + failures.join(","));
  } finally {
    stopTracking?.();
    useWorkspaceStore.setState({ inputConfig: previous, ...(pan && { loupeWheelZoom: previousWheelZoom }) });
  }
}
