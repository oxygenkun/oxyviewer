import { FULL_NEIGHBORS } from "@/generated/contracts";
import { useCallback, useEffect, useEffectEvent, useState } from "react";
import { predecodeFullImage } from "@/lib/preview/fullPredecode";
import { isTauri } from "@/lib/api";
import type { AssetSummary, HeifDecodeStatus } from "@/types";
import { HeifTileCanvas } from "./HeifTileCanvas";

const ignoreSize = () => {};
const identity = (asset: AssetSummary) =>
  `${asset.path}\0${asset.id}\0${asset.kind}\0${asset.modifiedAtMs}\0${asset.sizeBytes}`;

/** One speculative full image at a time; the current image opens the gate. */
export function LoupePredecoder({ getAsset, activeIndex, backward, count, ready, displaySharpening }: {
  getAsset: (index: number) => AssetSummary | undefined;
  activeIndex: number;
  backward: boolean;
  count: number;
  ready: boolean;
  displaySharpening: boolean;
}) {
  const [completed, setCompleted] = useState<Set<string>>(() => new Set());
  const offsets = !ready || activeIndex < 0 ? FULL_NEIGHBORS.waiting
    : backward ? FULL_NEIGHBORS.backward : FULL_NEIGHBORS.forward;
  let next: AssetSummary | undefined;
  for (const offset of offsets.slice(0, count)) {
    const asset = getAsset(activeIndex + offset);
    if (asset && asset.kind !== FULL_NEIGHBORS.skip && !completed.has(identity(asset))) {
      next = asset;
      break;
    }
  }
  const key = next ? identity(next) : undefined;
  const finish = useCallback(() => {
    if (key) setCompleted((previous) => new Set([...previous, key]));
  }, [key]);
  const heifStatus = useCallback((status: HeifDecodeStatus) => {
    if (status === "failed" || status === "cancelled") finish();
  }, [finish]);
  const tileDelivery = next?.kind === "heif" && isTauri();
  // Page and label updates can replace an unchanged summary. Only a change
  // of source or delivery path should interrupt an in-flight decode.
  const readCandidate = useEffectEvent(() => next);
  useEffect(() => {
    const candidate = readCandidate();
    if (!candidate || tileDelivery) return;
    const controller = new AbortController();
    void predecodeFullImage(candidate, controller.signal)
      .catch(() => undefined)
      .finally(() => { if (!controller.signal.aborted) finish(); });
    return () => controller.abort();
  }, [key, tileDelivery, finish]);
  if (!next || !tileDelivery) return null;
  return <div aria-hidden="true" style={{ position: "absolute", width: 0, height: 0, overflow: "hidden", pointerEvents: "none" }}>
    <HeifTileCanvas key={key} asset={next} displaySharpening={displaySharpening}
      priority="preload" onImageSize={ignoreSize} onStatus={heifStatus} onPresentationReady={finish} />
  </div>;
}
