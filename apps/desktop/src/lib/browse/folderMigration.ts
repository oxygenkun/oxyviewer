import type { FolderMigrationStatus } from "@/generated/contracts";
import type { MessageKey } from "@/lib/i18n";
import type { WorkspaceSnapshot } from "./workspacePersistence";
import { isSameOrDescendantPath, parentFolderPath, relativeFolderPath } from "./folderPaths";

type FolderMove = Pick<FolderMigrationStatus, "source" | "destination">;

export const migrationPhaseLabel = {
  checking: "folderMigrationChecking",
  copying: "folderMigrationCopying",
  switching: "folderMigrationSwitching",
  cleaning: "folderMigrationCleaning",
  complete: "folderMigrationComplete",
  failed: "folderMigrationFailed",
  interrupted: "folderMigrationInterrupted",
  sourceRetained: "folderMigrationSourceRetained",
  restored: "folderMigrationRestored",
} satisfies Record<FolderMigrationStatus["phase"], MessageKey>;

export function migrationInProgress(status: FolderMigrationStatus): boolean {
  return ["checking", "copying", "switching", "cleaning"].includes(status.phase);
}

export function remapMigratedPath(move: FolderMove, path: string): string {
  if (!isSameOrDescendantPath(move.source, path)) return path;
  const relative = relativeFolderPath(move.source, path);
  const separator = move.destination.includes("\\") ? "\\" : "/";
  return relative === "." ? move.destination : move.destination + separator + relative.replace(/[\\/]/g, separator);
}

export function remapMigratedWorkspace(workspace: WorkspaceSnapshot, move: FolderMove): WorkspaceSnapshot {
  const currentDirectories = { ...workspace.currentDirectories };
  const activeDirectory = workspace.activeRoot
    ? currentDirectories[workspace.activeRoot] ?? workspace.activeRoot
    : undefined;
  const followsActive = activeDirectory !== undefined && isSameOrDescendantPath(move.source, activeDirectory);
  let destinationDirectory = currentDirectories[move.destination] ?? move.destination;
  for (const [root, path] of Object.entries(currentDirectories)) {
    if (!isSameOrDescendantPath(move.source, path)) continue;
    destinationDirectory = remapMigratedPath(move, path);
    if (root === move.source) delete currentDirectories[root];
    else currentDirectories[root] = parentFolderPath(move.source);
  }
  currentDirectories[move.destination] = followsActive ? remapMigratedPath(move, activeDirectory) : destinationDirectory;
  return {
    ...workspace,
    activeRoot: followsActive ? move.destination : workspace.activeRoot,
    currentDirectories,
  };
}
