import { useMutation, useQueryClient } from "@tanstack/react-query";
import { useMemo } from "react";
import type { MarkCommand } from "@/lib/ui/viewerCommands";
import { patchMetadata } from "@/lib/api";
import { markingPatchForAction } from "@/lib/assets/assetMarking";
import { refreshTagQueries, TAG_MUTATION_SCOPE, toggleAssetCustomTag } from "@/lib/assets/tagActions";
import { applyMetadataProjectionPatch, useMetadataProjectionStore } from "@/lib/projection/metadataProjection";
import { useWorkspaceStore } from "@/store";
import type { AssetSummary, MetadataPatch } from "@/types";

export function useMarkingCommand(assets: AssetSummary[], fallbackActive?: AssetSummary) {
  const queryClient = useQueryClient();
  const activeId = useWorkspaceStore((state) => state.activeId);
  const activeAsset = useMemo(
    () => activeId ? assets.find((asset) => asset.id === activeId) : undefined,
    [assets, activeId],
  ) ?? fallbackActive;
  const projection = useMetadataProjectionStore(
    (state) => activeAsset ? state.records[activeAsset.path] : undefined,
  );
  const patch = useMutation({
    mutationFn: ({ paths, value }: { paths: string[]; value: MetadataPatch }) =>
      patchMetadata(paths, value),
    onSuccess: (_data, { paths, value }) => applyMetadataProjectionPatch(paths, value),
    onSettled: async () => {
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["asset-details"] }),
        queryClient.invalidateQueries({ queryKey: ["assets"] }),
        queryClient.invalidateQueries({ queryKey: ["preload-assets"] }),
        queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets"] }),
        queryClient.invalidateQueries({ queryKey: ["tag-browse-page"] }),
      ]);
    },
  });
  const repeatTag = useMutation({
    scope: TAG_MUTATION_SCOPE,
    mutationFn: ({ paths, tagId }: { paths: string[]; tagId: number }) => toggleAssetCustomTag(paths, tagId),
    // A mixed selection can have successful writes before another write fails.
    onSettled: () => refreshTagQueries(queryClient),
  });

  return (actions: MarkCommand[]) => {
    const { selectedIds, lastTagId } = useWorkspaceStore.getState();
    const selected = assets.filter((asset) => selectedIds.includes(asset.id));
    const targets = selected.length ? selected : activeAsset ? [activeAsset] : [];
    if (targets.some(asset => asset.kind === "video")) return false;
    const paths = targets.map(asset => asset.path);
    if (actions[0] === "marking.repeatLastTag") {
      if (lastTagId !== undefined && paths.length) repeatTag.mutate({ paths, tagId: lastTagId });
      return true;
    }
    if (!paths.length) return false;
    const value: MetadataPatch = {};
    for (const action of actions) {
      const change = markingPatchForAction(action, projection?.colorLabel ?? activeAsset?.colorLabel ?? undefined);
      if (!change) return false;
      Object.assign(value, change);
    }
    patch.mutate({ paths, value });
    return true;
  };
}
