import { useEffect } from "react";
import { requestMetadata } from "@/lib/api";
import { observeVisibleMetadata } from "@/lib/projection/metadataProjection";
import type { AssetSummary } from "@/types";

export function useVisibleMetadata(assets: readonly AssetSummary[]): void {
  const sources = new Map<string, string>();
  let signature = "";
  for (const asset of assets) {
    if (asset.kind === "video") continue;
    const version = `${asset.modifiedAtMs}:${asset.sizeBytes}:${asset.hasSidecar}`;
    sources.set(asset.path, version);
    signature += `${asset.path}\0${version}\0`;
  }
  useEffect(() => {
    if (sources.size) return observeVisibleMetadata(sources, requestMetadata);
  }, [signature]);
}
