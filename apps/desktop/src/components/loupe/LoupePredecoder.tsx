import { FULL_NEIGHBORS } from "@/generated/contracts";
import { useCallback, useEffect, useEffectEvent, useRef, useState, type RefObject } from "react";
import { imageSourceKey } from "@/lib/preview/preview";
import { canContinueFullPredecode, predecodeFullImage } from "@/lib/preview/fullPredecode";
import { isTauri } from "@/lib/api";
import type { AssetSummary, HeifDecodeStatus } from "@/types";
import { HeifTileCanvas } from "./HeifTileCanvas";

const ignoreSize = () => {};

interface NeighborProps {
  getAsset: (index: number) => AssetSummary | undefined;
  activeIndex: number;
  backward: boolean;
  count: number;
  ready: boolean;
  displaySharpening: boolean;
}

interface PendingFile {
  key: string;
  controller: AbortController;
  finish?: () => void;
}

// The completed set and HEIF session belong to one selection. An ordinary
// file can remain the next candidate when stepping onto a ready neighbor.
export function LoupePredecoder({ selection, ...props }: NeighborProps & { selection: string }) {
  const pending = useRef<PendingFile | undefined>(undefined);
  return <NeighborSequence key={selection} {...props} pending={pending} />;
}

function NeighborSequence({ getAsset, activeIndex, backward, count, ready, displaySharpening, pending }:
  NeighborProps & { pending: RefObject<PendingFile | undefined> }) {
  const [completed, setCompleted] = useState<Set<string>>(() => new Set());
  const offsets = !ready || activeIndex < 0 ? FULL_NEIGHBORS.waiting
    : backward ? FULL_NEIGHBORS.backward : FULL_NEIGHBORS.forward;
  let next: AssetSummary | undefined;
  for (const offset of offsets.slice(0, count)) {
    const asset = getAsset(activeIndex + offset);
    if (asset && asset.kind !== FULL_NEIGHBORS.skip && !completed.has(imageSourceKey(asset))) {
      next = asset;
      break;
    }
  }
  const key = next ? imageSourceKey(next) : undefined;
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
    if (!candidate || !key || tileDelivery) return;
    if (pending.current?.key !== key || !canContinueFullPredecode(candidate, pending.current.controller.signal)) {
      pending.current?.controller.abort();
      const controller = new AbortController();
      const request: PendingFile = { key, controller };
      pending.current = request;
      void predecodeFullImage(candidate, controller.signal)
        .catch(() => undefined)
        .finally(() => {
          if (pending.current !== request) return;
          pending.current = undefined;
          request.finish?.();
        });
    }
    const file = pending.current;
    file.finish = finish;
    return () => {
      file.finish = undefined;
      // A cache hit may reopen the gate in a follow-up effect. Give it the
      // same microtask handoff as the mounted preview request lifetime.
      queueMicrotask(() => {
        if (pending.current !== file || file.finish) return;
        pending.current = undefined;
        file.controller.abort();
      });
    };
  }, [key, tileDelivery, finish, pending]);
  if (!next || !tileDelivery) return null;
  return <div aria-hidden="true" style={{ position: "absolute", width: 0, height: 0, overflow: "hidden", pointerEvents: "none" }}>
    <HeifTileCanvas key={key} asset={next} displaySharpening={displaySharpening}
      priority="preload" onImageSize={ignoreSize} onStatus={heifStatus} onPresentationReady={finish} />
  </div>;
}
