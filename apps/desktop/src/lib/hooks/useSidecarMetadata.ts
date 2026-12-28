import { useEffect, useRef } from "react";
import { requestMetadata } from "@/lib/api";
import { acceptMetadataProjections } from "@/lib/projection/metadataProjection";
import { CandidateCursor, type CandidatePages } from "@/lib/browse/candidatePages";

function listing(scopeKey: string) {
  return {
    scopeKey, requested: new Map<string, string>(), cursor: new CandidateCursor(),
    timer: undefined as ReturnType<typeof setTimeout> | undefined,
    running: false, enabled: false,
  };
}

/** Append immutable pages without postponing the first batch or overlapping
 * reads. A refreshed directory owns a new cursor and version history. */
export function useSidecarMetadata(scopeKey: string, pages: CandidatePages, enabled = true): void {
  const current = useRef<ReturnType<typeof listing> | null>(null);
  useEffect(() => {
    if (!enabled) return;
    const state = current.current?.scopeKey === scopeKey ? current.current : listing(scopeKey);
    current.current = state;
    state.enabled = true;
    return () => {
      state.enabled = false;
      clearTimeout(state.timer);
      state.timer = undefined;
    };
  }, [scopeKey, enabled]);

  useEffect(() => {
    const state = current.current;
    if (!enabled || !state) return;
    const { requested, cursor } = state;
    cursor.update(pages);
    if (state.running || state.timer !== undefined) return;
    const nextBatch = async () => {
      state.timer = undefined;
      const batch: string[] = [];
      // Bound the scan even when the entire folder has no sidecars.
      for (let scanned = 0; scanned < 2048 && batch.length < 32; scanned++) {
        const asset = cursor.next();
        if (!asset) {
          if (!batch.length) return;
          break;
        }
        if (!asset.hasSidecar) continue;
        const version = `${asset.modifiedAtMs}:${asset.sizeBytes}`;
        if (requested.get(asset.path) === version) continue;
        requested.set(asset.path, version);
        batch.push(asset.path);
      }
      state.running = true;
      try {
        if (batch.length) {
          const result = await requestMetadata(batch, "background");
          if (current.current === state) acceptMetadataProjections(result);
        }
      } catch {
        for (const path of batch) requested.delete(path);
        cursor.rewind();
        return;
      } finally {
        state.running = false;
      }
      if (state.enabled) state.timer = setTimeout(() => { void nextBatch(); }, batch.length ? 200 : 0);
    };
    state.timer = setTimeout(() => { void nextBatch(); }, 200);
  }, [scopeKey, pages, enabled]);
}
