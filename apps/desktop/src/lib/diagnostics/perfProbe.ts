import { imageSourceKey } from "@/lib/preview/preview";
import type { AssetSummary, PerfMark } from "@/types";

/**
 * Lightweight performance probe for the end-to-end performance harness
 * (docs/PERF_E2E.md). Instrumentation sites call `perfMark`
 * unconditionally; every call is a no-op until `activatePerfProbe` runs, so
 * normal app usage pays only a boolean check per call.
 */
let active = false;
const marks: PerfMark[] = [];
const listeners = new Set<(mark: PerfMark) => void>();
let zoomTarget: { key: string; selection: number; signal: AbortSignal } | undefined;

// Keep the source identity local. Only the replay's selection number may be logged.
export function trackZoomSelection(asset: AssetSummary, selection: number, signal: AbortSignal) {
  if (!active) return;
  // HEIF has its own session/generation trace instead of a generated Full.
  if (asset.kind === "heif" || asset.kind === "video") {
    zoomTarget = undefined;
    return;
  }
  const target = { key: imageSourceKey(asset), selection, signal };
  zoomTarget = target;
  return () => {
    if (zoomTarget === target) zoomTarget = undefined;
  };
}

export function zoomSelectionFor(asset: AssetSummary) {
  return zoomTarget && !zoomTarget.signal.aborted && zoomTarget.key === imageSourceKey(asset)
    ? zoomTarget.selection : undefined;
}

export function activatePerfProbe(): void {
  active = true;
  // Whole-folder warming exceeds Chromium's default 250 resource entries.
  // Keep later loupe delivery timings observable only in explicit perf runs.
  performance.setResourceTimingBufferSize?.(8192);
}

export function isPerfActive(): boolean {
  return active;
}

export function perfMark(name: string, detail?: Record<string, unknown>): void {
  if (!active) return;
  const mark: PerfMark = { name, t: performance.now(), detail };
  marks.push(mark);
  for (const listener of listeners) listener(mark);
}

export function onPerfMark(listener: (mark: PerfMark) => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

export function perfSnapshot(): PerfMark[] {
  return [...marks];
}

/** Finds the first mark matching `name`, optionally filtered by detail. */
export function findMark(
  name: string,
  detailKey?: string,
  detailValue?: unknown,
): PerfMark | undefined {
  return marks.find((mark) =>
    mark.name === name
    && (detailKey === undefined || String(mark.detail?.[detailKey]) === String(detailValue))
  );
}
