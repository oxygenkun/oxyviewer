import type { QueryClient } from "@tanstack/react-query";
import type { AssetQuery } from "@/types";
import { getAssetTagAssignmentsByPath, setAssetCustomTag } from "@/lib/api";

// Serialize manual edits and shortcut toggles, including across view changes.
export const TAG_MUTATION_SCOPE = { id: "asset-tags" };

export async function refreshTagQueries(queryClient: QueryClient): Promise<void> {
  await Promise.all([
    "custom-tags", "asset-tag-assignments", "tag-sync-status",
    "tag-browse-revision", "asset-details", "assets", "preload-assets", "progressive-metadata-assets",
  ].map((key) => queryClient.invalidateQueries({ queryKey: [key] })));
}

/** Background imports update only affected assignments and active tag filters. */
export async function refreshImportedTagQueries(queryClient: QueryClient, paths: ReadonlySet<string>): Promise<void> {
  await queryClient.invalidateQueries({
    predicate: ({ queryKey }) => {
      const [kind, targets] = queryKey;
      if (kind === "custom-tags" || kind === "tag-sync-status" || kind === "tag-browse-revision") return true;
      if (kind === "asset-tag-assignments") {
        return Array.isArray(targets) && (paths.has("") || targets.some((path) => paths.has(path)));
      }
      if (kind === "assets" || kind === "progressive-metadata-assets") {
        const query = queryKey[3] as AssetQuery | undefined;
        return (query?.tagPresence ?? "all") !== "all" || Boolean(query?.tagIds?.length);
      }
      return false;
    },
  });
}

export async function toggleAssetCustomTag(paths: string[], tagId: number): Promise<void> {
  // Read the committed assignments rather than a potentially stale UI cache.
  const assignments = await getAssetTagAssignmentsByPath(paths);
  const assigned = new Set(assignments
    .filter((row) => row.assignments.some((item) => item.tag.id === tagId && item.assignedCount > 0))
    .map((row) => row.path));
  const remove = paths.filter((path) => assigned.has(path));
  const add = paths.filter((path) => !assigned.has(path));
  if (remove.length) await setAssetCustomTag(remove, tagId, false);
  if (add.length) await setAssetCustomTag(add, tagId, true);
}
