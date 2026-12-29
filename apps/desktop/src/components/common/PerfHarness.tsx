import { getBrowserImageStats } from "@/lib/cache/browserImageCache";
import { runMixedBrowse } from "@/lib/diagnostics/mixedBrowse";
import { runTagBrowseStress } from "@/lib/diagnostics/tagBrowseStress";
import { observeFolderFrames } from "@/lib/diagnostics/folderFrames";
import { runFolderSwitchProbe } from "@/lib/diagnostics/folderThumbnailProbe";
import { runResourceStress } from "@/lib/diagnostics/resourceStress";
import { exerciseVideoPlayback } from "@/lib/diagnostics/videoPlayback";
import { useEffect, useRef } from "react";
import { writePerfReport } from "@/lib/api";
import {
  activatePerfProbe,
  onPerfMark,
  perfMark,
  perfSnapshot,
} from "@/lib/diagnostics/perfProbe";
import { useWorkspaceStore } from "@/store";
import { getFolderThumbnailStats } from "@/lib/cache/folderThumbnailCache";
import type { AssetSummary, FolderSession, PerfMark, PerfScenario } from "@/types";

interface PerfHarnessProps {
  scenario: PerfScenario;
  session?: FolderSession;
  assets: AssetSummary[];
  assetsLoading: boolean;
  onOpenPath: (path: string) => Promise<void>;
}

const DEFAULT_TIMEOUT_MS = 30_000;

/**
 * Await token syntax: `mark-name`, `mark-name@level` (shorthand for the
 * semantic detail.stage), or `mark-name@key=value` matched on any detail field.
 * Alternatives separated by `|` accept either delivery representation.
 * Image marks are restricted to the selected asset's large loupe image.
 */
function matchToken(token: string, scenario: Pick<PerfScenario, "selectName" | "scrollToEnd">): (mark: PerfMark) => boolean {
  if (token.includes("|")) {
    const options = token.split("|").map(option => matchToken(option, scenario));
    return (mark: PerfMark) => options.some(matches => matches(mark));
  }
  const atIndex = token.indexOf("@");
  const name = atIndex === -1 ? token : token.slice(0, atIndex);
  const condition = atIndex === -1 ? undefined : token.slice(atIndex + 1);
  const equalsIndex = condition?.indexOf("=") ?? -1;
  const key = condition === undefined
    ? undefined
    : equalsIndex === -1
      ? "stage"
      : condition.slice(0, equalsIndex);
  const value = condition === undefined
    ? undefined
    : equalsIndex === -1
      ? condition
      : condition.slice(equalsIndex + 1);
  return (mark: PerfMark) => (
    mark.name === name
    && (!scenario.selectName || mark.detail?.assetName === scenario.selectName)
    && (name !== "image:loaded" || mark.detail?.large === !scenario.scrollToEnd)
    && (name !== "heif:all-tiles-painted" || (
      mark.detail?.failed === 0 && mark.detail?.allSettled === true && mark.detail?.canvasVisibility === "visible"
    ))
    && (key === undefined || String(mark.detail?.[key]) === String(value))
  );
}

// A cold folder can emit thousands of marks. Replay the existing prefix
// once, then test only new events against the remaining conditions.
export function watchCompletion(
  scenario: Pick<PerfScenario, "awaitMarks" | "selectName" | "scrollToEnd">,
  finish: (reason: "complete" | "failed") => void,
) {
  const pending = new Set(scenario.awaitMarks.map(token => matchToken(token, scenario)));
  let failed = false;
  const accept = (mark: PerfMark) => {
    if (mark.name === "resource:stress-failed") failed = true;
    for (const matches of pending) {
      if (matches(mark)) pending.delete(matches);
    }
  };
  const check = () => {
    if (!failed && pending.size) return;
    unsubscribe();
    finish(failed ? "failed" : "complete");
  };
  const unsubscribe = onPerfMark(mark => {
    accept(mark);
    check();
  });
  // A failure anywhere in the prefix takes precedence over an earlier match.
  for (const mark of perfSnapshot()) accept(mark);
  check();
  return unsubscribe;
}

/**
 * Drives one automated performance scenario through the real UI path
 * (open folder → first page → select → loupe) and writes a JSON mark report
 * for tests/perf/perf-e2e.mjs. Renders nothing; see docs/PERF_E2E.md.
 */
export function PerfHarness({
  scenario,
  session,
  assets,
  assetsLoading,
  onOpenPath,
}: PerfHarnessProps) {
  const assetsRef = useRef(assets);
  assetsRef.current = assets;
  const stressRef = useRef(false);
  const stressAbort = useRef<AbortController | undefined>(undefined);
  const openedRef = useRef(false);
  const firstPageRef = useRef(false);
  const selectedRef = useRef(false);
  const doneRef = useRef(false);

  useEffect(() => {
    if (scenario.name === "video-playback" && scenario.selectName) {
      return exerciseVideoPlayback(scenario.selectName);
    }
  }, [scenario]);

  useEffect(() => {
    // Read-only browser probe, exposed only by an explicitly injected scenario.
    Object.defineProperty(window, "__oxyPerfInspect", {
      configurable: true,
      value: () => ({ marks: perfSnapshot(), retained: getFolderThumbnailStats(), browserImages: getBrowserImageStats() }),
    });
    return () => { Reflect.deleteProperty(window, "__oxyPerfInspect"); };
  }, []);

  useEffect(() => {
    activatePerfProbe();
    if (openedRef.current) return;
    openedRef.current = true;
    perfMark("harness:start", { scenario: scenario.name });
    // Otherwise a fast first page can submit a grid of thumbnails before
    // the strip mounts, changing the cold workload between identical runs.
    if (scenario.resourceStress === "filmstrip-scroll") useWorkspaceStore.getState().setView("loupe");
    void onOpenPath(scenario.folder);
  }, [onOpenPath, scenario]);

  useEffect(() => {
    if (firstPageRef.current || doneRef.current || !session || assetsLoading) return;
    let cancelled = false;
    // Double rAF: one frame for React commit, one for the browser paint. The
    // effect re-runs if assetsLoading flips again, so only record firstPageRef
    // once the paint mark actually fires.
    requestAnimationFrame(() =>
      requestAnimationFrame(() => {
        if (cancelled || doneRef.current) return;
        firstPageRef.current = true;
        perfMark("harness:first-page-painted");
        if (scenario.scrollToEnd) {
          const scroller = document.querySelector<HTMLElement>(".asset-scroll");
          if (scroller) {
            perfMark("harness:viewport-jump", { assetName: scenario.selectName });
            scroller.scrollTop = scroller.scrollHeight;
            scroller.dispatchEvent(new Event("scroll", { bubbles: true }));
          }
        }
      })
    );
    return () => {
      cancelled = true;
    };
  }, [assetsLoading, scenario.scrollToEnd, scenario.selectName, session]);

  useEffect(() => {
    if (
      selectedRef.current
      || doneRef.current
      || Boolean(scenario.resourceStress)
      || !scenario.selectName
      || scenario.scrollToEnd
      || !session
      || assetsLoading
    ) return;
    const asset = assets.find((item) => item.name === scenario.selectName);
    if (!asset) return;
    selectedRef.current = true;
    const { select, setView } = useWorkspaceStore.getState();
    perfMark("harness:select", { assetName: asset.name });
    select(asset.id);
    if (scenario.enterLoupe !== false) setView("loupe");
  }, [assets, assetsLoading, scenario, session]);

  useEffect(() => {
    const controller = new AbortController();
    stressAbort.current = controller;
    return () => controller.abort();
  }, []);

  useEffect(() => {
    if (!scenario.resourceStress || !session || assetsLoading || stressRef.current) return;
    const controller = stressAbort.current!;
    // StrictMode may clean up the initial effect before any work starts.
    queueMicrotask(() => {
      if (controller.signal.aborted) return;
      stressRef.current = true;
      const run = scenario.resourceStress === "tag-browser"
        ? runTagBrowseStress(session.rootPath, controller.signal)
        : scenario.resourceStress === "mixed-browse" || scenario.resourceStress === "mixed-control"
        ? runMixedBrowse(session.rootPath, assetsRef.current, controller.signal, scenario.resourceStress)
        : scenario.resourceStress === "folder-switch"
        ? runFolderSwitchProbe(session.rootPath, onOpenPath, () => assetsRef.current, controller.signal)
        : runResourceStress(scenario.resourceStress!, () => assetsRef.current, controller.signal, scenario.expectedAssets ?? undefined);
      void run.catch((error) => {
        if (!controller.signal.aborted) perfMark("resource:stress-failed", { message: String(error) });
      });
    });
  }, [scenario, session?.id, assetsLoading]);

  useEffect(() => {
    const frames = scenario.resourceStress === "folder-thumbnails" || scenario.resourceStress === "folder-switch"
      ? observeFolderFrames() : undefined;
    const finalize = (reason: "complete" | "timeout" | "failed") => {
      if (doneRef.current) return;
      doneRef.current = true;
      stressAbort.current?.abort();
      perfMark("harness:done", { reason, ...(frames && { folderFrames: frames.report() }) });
      void writePerfReport(scenario.reportPath, {
        scenario: scenario.name,
        generatedAt: new Date().toISOString(),
        userAgent: navigator.userAgent,
        marks: perfSnapshot(),
      });
    };
    const unsubscribe = watchCompletion(scenario, finalize);
    const timer = setTimeout(() => finalize("timeout"), scenario.timeoutMs ?? DEFAULT_TIMEOUT_MS);
    return () => {
      frames?.stop();
      unsubscribe();
      clearTimeout(timer);
    };
  }, [scenario]);

  return null;
}
