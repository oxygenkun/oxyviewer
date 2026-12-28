import { flushSync } from "react-dom";
import { getBrowserImageStats, isBrowserImageReady } from "@/lib/cache/browserImageCache";
import { heifDisplayKey } from "@/lib/preview/preview";
import { onPerfMark, perfMark } from "./perfProbe";
import { visibleHeifLayer } from "./loupeTileCoverage";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary } from "@/types";

/** Inspect the two default neighbors without advancing on a timer. The isolated
 * fixture supplies three HIFs with unsharpened JPEG delivery, in browse order. */
export async function runHeifPreloadProbe(assets: readonly AssetSummary[], signal: AbortSignal, pressure: boolean) {
  const photos = assets.slice(0, 3);
  if (photos.length !== 3 || photos.some(asset => asset.kind !== "heif")) {
    throw new Error("HEIF preload requires three consecutive HIF files");
  }
  const [first, second, third] = photos;
  signal.throwIfAborted();
  const skipped = await new Promise<boolean>((resolve, reject) => {
    const abort = () => { stop(); reject(signal.reason); };
    const stop = onPerfMark(mark => {
      if (mark.detail?.assetName !== third.name) return;
      const declined = mark.name === "heif:preload-budget";
      if (!declined && !(mark.name === "image:loaded" && mark.detail.stage === "full")) return;
      stop();
      signal.removeEventListener("abort", abort);
      resolve(declined);
    });
    signal.addEventListener("abort", abort, { once: true });
    useWorkspaceStore.getState().select(first.id);
    useWorkspaceStore.setState({ view: "loupe", displaySharpening: false, fullPredecodeCount: 2 });
  });
  signal.throwIfAborted();
  const cached = photos.map(asset => isBrowserImageReady(heifDisplayKey(asset, false)));
  perfMark("navigation:preload", { cached, skipped, ...getBrowserImageStats() });
  if (pressure !== skipped || !cached[0] || !cached[1] || cached[2] === skipped) {
    throw new Error("Unexpected retained HEIF set after neighbor predecode");
  }
  // Exercise the retained nodes without allowing another speculative load.
  for (const asset of skipped ? [second, first] : [second, third, first]) {
    flushSync(() => {
      useWorkspaceStore.setState({ fullPredecodeCount: 0 });
      useWorkspaceStore.getState().select(asset.id);
    });
    const render = document.querySelector<HTMLElement>(".loupe__render");
    if (render?.dataset.assetId !== asset.id || render.dataset.fullReady !== "true" || !visibleHeifLayer(render)) {
      throw new Error(`HEIF preload did not display ${asset.name} on return`);
    }
  }
  perfMark("resource:stress-complete", { mode: pressure ? "heif-preload-pressure" : "heif-preload" });
}

/** Real renderer/IPC round trips, enabled only by the isolated performance harness. */
export async function runNavigationCacheProbe(assets: readonly AssetSummary[], signal: AbortSignal): Promise<void> {
  const pair = assets.slice(0, 2);
  if (pair.length !== 2) throw new Error("Cache navigation requires two distinct assets");
  const wait = (ms: number) => new Promise<void>((resolve, reject) => {
    signal.throwIfAborted();
    const abort = () => { clearTimeout(timer); reject(signal.reason); };
    const timer = window.setTimeout(() => { signal.removeEventListener("abort", abort); resolve(); }, ms);
    signal.addEventListener("abort", abort, { once: true });
  });
  const displayed = (asset: AssetSummary) => {
    const render = document.querySelector<HTMLElement>(".loupe__render");
    if (render?.dataset.assetId !== asset.id || render.dataset.fullReady !== "true") return false;
    if (asset.kind === "heif") {
      if (!document.querySelector('.statusbar__preview [data-preview-state="complete"]')) return false;
      return Boolean(visibleHeifLayer(render));
    }
    const image = render.querySelector<HTMLImageElement>(":scope > .thumbnail img:not(.thumbnail__pending-image)");
    // A retained folder Blob can paint before the full JPEG. Both warmup
    // and returns must compare the same level under the 150 ms deadline.
    return Boolean(image?.complete && image.naturalWidth);
  };
  for (const displaySharpening of pair[0].kind === "heif" ? [false, true] : [false]) {
    useWorkspaceStore.setState({ view: "loupe", displaySharpening, inspectorOpen: false });
    const warmedSources = new Map<string, string>();
    for (const asset of pair) {
      let fullReady = asset.kind !== "heif";
      const stop = onPerfMark((mark) => {
        if (mark.detail?.assetName === asset.name && (
          mark.name === "heif:all-tiles-painted"
          || (mark.name === "image:loaded" && mark.detail?.stage === "full")
        )) fullReady = true;
      });
      try {
        useWorkspaceStore.getState().select(asset.id);
        const deadline = performance.now() + 15_000;
        while ((!displayed(asset) || !fullReady) && performance.now() < deadline) await wait(20);
        if (!displayed(asset) || !fullReady) throw new Error(`Warmup never displayed ${asset.name}`);
        const image = document.querySelector<HTMLImageElement>(".loupe__render > .thumbnail img:not(.thumbnail__pending-image)");
        if (image) warmedSources.set(asset.id, image.src);
      } finally { stop(); }
    }
    for (const asset of [pair[0], pair[1], pair[0], pair[1]]) {
      let cacheHit = false;
      const stop = onPerfMark((mark) => {
        if (mark.name === "heif:memory-cache-hit" && mark.detail?.assetName === asset.name) cacheHit = true;
      });
      const started = performance.now();
      try {
        useWorkspaceStore.getState().select(asset.id);
        await wait(0);
        while (!displayed(asset) && performance.now() - started < 150) await wait(5);
        const elapsedMs = performance.now() - started;
        const image = document.querySelector<HTMLImageElement>(".loupe__render > .thumbnail img:not(.thumbnail__pending-image)");
        const correctSource = asset.kind === "heif" ? cacheHit : image?.src === warmedSources.get(asset.id);
        if (!displayed(asset) || elapsedMs > 150 || !correctSource) {
          throw new Error(`Cached return to ${asset.name} was not immediate (${elapsedMs.toFixed(1)} ms)`);
        }
        perfMark("navigation:cache-return", { assetName: asset.name, elapsedMs, displaySharpening, heifMemoryHit: cacheHit });
        await wait(50);
      } finally { stop(); }
    }
  }
  perfMark("resource:stress-complete", { mode: "navigation-cache" });
}
