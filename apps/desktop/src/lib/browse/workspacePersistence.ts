import { FULL_NEIGHBORS } from "@/generated/contracts";
import type { FolderRestoreState } from "./folderRestoration";
import type { FolderSort } from "./folderOrdering";
import { clampLayoutSize, LAYOUT_SIZE_LIMITS, type LayoutRegion } from "@/lib/ui/layoutSizing";
import type { TagFolderLayout, ThumbnailOrientation } from "@/types";

const FOLDER_FAILURES_KEY = "oxyviewer.folder-failures.v1";
const WORKSPACE_KEY = "oxyviewer.workspace.v1";
const ONBOARDING_KEY = "oxyviewer.folder-onboarding.v1";
const FOCUS_AREAS_KEY = "oxyviewer.focus-areas-visible.v1";
const LOUPE_CONTROLS_AUTO_HIDE_KEY = "oxyviewer.loupe-controls-auto-hide.v1";
const VIDEO_CONTROLS_AUTO_HIDE_KEY = "oxyviewer.video-controls-auto-hide.v1";
const VIDEO_CONTROLS_OPACITY_KEY = "oxyviewer.video-controls-opacity.v1";
export const VIDEO_CONTROLS_OPACITY = { min: 10, max: 100, defaultValue: 80 } as const;
const LOUPE_WHEEL_ZOOM_KEY = "oxyviewer.loupe-wheel-zoom.v1";
const UI_FONT_SCALE_KEY = "oxyviewer.ui-font-scale.v1";
const PEOPLE_MODULE_VISIBLE_KEY = "oxyviewer.people-module-visible.v1";
const AUTO_CHECK_UPDATES_KEY = "oxyviewer.auto-check-updates.v1";
const THUMBNAIL_ORIENTATIONS_KEY = "oxyviewer.thumbnail-orientations.v1";
const TAG_FOLDER_LAYOUT_KEY = "oxyviewer.tag-folder-layout.v1";
export const UI_FONT_SCALES = [0.8, 1, 1.25, 1.5, 1.75] as const;
export type UiFontScale = (typeof UI_FONT_SCALES)[number];
const LAYOUT_SIZE_KEYS: Record<LayoutRegion, string> = {
  leftPanel: "oxyviewer.left-panel-width.v1",
  inspector: "oxyviewer.inspector-width.v1",
  filmstrip: "oxyviewer.loupe-filmstrip-height.v1",
};
const METADATA_VISIBILITY_KEYS = {
  grid: "oxyviewer.grid-metadata-visible.v1",
  loupe: "oxyviewer.loupe-metadata-visible.v1",
} as const;

export interface WorkspaceSnapshot {
  activeRoot?: string;
  currentDirectories: Record<string, string>;
  folderSort?: FolderSort;
  folderDragEnabled?: boolean;
  lastFolderMigration?: number;
}

interface StorageLike {
  getItem(key: string): string | null;
  setItem(key: string, value: string): void;
}

export function loadTagFolderLayout(): TagFolderLayout {
  try { return window.localStorage.getItem(TAG_FOLDER_LAYOUT_KEY) === "tree" ? "tree" : "flat"; }
  catch { return "flat"; }
}

export function saveTagFolderLayout(layout: TagFolderLayout): void {
  try { window.localStorage.setItem(TAG_FOLDER_LAYOUT_KEY, layout); }
  catch { /* The current session can still switch layouts. */ }
}

/** Only settled failures are durable; an interrupted check retains its old failure. */
export function loadFolderFailures(storage: StorageLike = window.localStorage): FolderRestoreState[] {
  try {
    const parsed: unknown = JSON.parse(storage.getItem(FOLDER_FAILURES_KEY) ?? "[]");
    if (!Array.isArray(parsed)) return [];
    const seen = new Set<string>();
    return parsed.flatMap(item => {
      if (!item || typeof item.rootPath !== "string" || !item.rootPath ||
        item.status !== "failed" || seen.has(item.rootPath)) return [];
      seen.add(item.rootPath);
      return [{ rootPath: item.rootPath, status: "failed" as const,
        error: typeof item.error === "string" ? item.error : undefined }];
    });
  } catch { return []; }
}

export function saveFolderFailures(states: FolderRestoreState[], storage: StorageLike = window.localStorage): void {
  try {
    storage.setItem(FOLDER_FAILURES_KEY, JSON.stringify(states.filter(state => state.status === "failed")
      .map(({ rootPath, error }) => ({ rootPath, status: "failed", error }))));
  } catch { /* Storage availability must not prevent browsing or retrying. */ }
}

const emptySnapshot = (): WorkspaceSnapshot => ({ currentDirectories: {} });

export function parseWorkspaceSnapshot(value: string | null): WorkspaceSnapshot {
  if (!value) return emptySnapshot();
  try {
    const parsed = JSON.parse(value) as Partial<WorkspaceSnapshot>;
    const currentDirectories = parsed.currentDirectories;
    if (!currentDirectories || typeof currentDirectories !== "object" || Array.isArray(currentDirectories)) {
      return emptySnapshot();
    }
    return {
      activeRoot: typeof parsed.activeRoot === "string" ? parsed.activeRoot : undefined,
      lastFolderMigration: Number.isSafeInteger(parsed.lastFolderMigration) ? parsed.lastFolderMigration : undefined,
      folderSort: parsed.folderSort === "import" || parsed.folderSort === "nameAscending" ||
        parsed.folderSort === "nameDescending" ? parsed.folderSort : undefined,
      folderDragEnabled: typeof parsed.folderDragEnabled === "boolean"
        ? parsed.folderDragEnabled
        : undefined,
      currentDirectories: Object.fromEntries(
        Object.entries(currentDirectories).filter(
          (entry): entry is [string, string] => typeof entry[1] === "string",
        ),
      ),
    };
  } catch {
    return emptySnapshot();
  }
}

export function loadWorkspace(storage: StorageLike = window.localStorage): WorkspaceSnapshot {
  return parseWorkspaceSnapshot(storage.getItem(WORKSPACE_KEY));
}

export function saveWorkspace(
  snapshot: WorkspaceSnapshot,
  storage: StorageLike = window.localStorage,
): void {
  storage.setItem(WORKSPACE_KEY, JSON.stringify(snapshot));
}

export function recoverMissingCurrentDirectory(
  snapshot: WorkspaceSnapshot,
  rootPath: string,
  failedDirectory: string,
): WorkspaceSnapshot {
  if (snapshot.currentDirectories[rootPath] !== failedDirectory) return snapshot;
  return {
    ...snapshot,
    currentDirectories: { ...snapshot.currentDirectories, [rootPath]: rootPath },
  };
}

export type FolderOnboarding = "new" | "reset" | "grid" | "loupe" | "inspector" | "done";

export function loadFolderOnboarding(storage?: StorageLike): FolderOnboarding {
  try {
    const value = (storage ?? window.localStorage).getItem(ONBOARDING_KEY);
    switch (value) {
      case "reset":
      case "grid":
      case "loupe":
      case "inspector":
      case "done":
        return value;
      default:
        return "new";
    }
  } catch { return "new"; }
}

export function saveFolderOnboarding(value: Exclude<FolderOnboarding, "new">, storage?: StorageLike): void {
  try {
    (storage ?? window.localStorage).setItem(ONBOARDING_KEY, value);
  } catch { /* The guide still works for the current session. */ }
}

export function parseThumbnailOrientations(value: string | null): Record<string, ThumbnailOrientation> {
  if (!value) return {};
  try {
    const parsed: unknown = JSON.parse(value);
    if (!parsed || typeof parsed !== "object" || Array.isArray(parsed)) return {};
    return Object.fromEntries(
      Object.entries(parsed).filter(
        (entry): entry is [string, ThumbnailOrientation] =>
          entry[1] === "landscape" || entry[1] === "portrait",
      ),
    );
  } catch {
    return {};
  }
}

export function loadThumbnailOrientations(storage?: StorageLike): Record<string, ThumbnailOrientation> {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return {};
  try {
    return parseThumbnailOrientations(resolved.getItem(THUMBNAIL_ORIENTATIONS_KEY));
  } catch {
    return {};
  }
}

export function saveThumbnailOrientations(
  orientations: Record<string, ThumbnailOrientation>,
  storage?: StorageLike,
): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(THUMBNAIL_ORIENTATIONS_KEY, JSON.stringify(orientations));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function loadFocusAreasVisible(storage?: StorageLike): boolean {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return false;
  try {
    return resolved.getItem(FOCUS_AREAS_KEY) === "true";
  } catch {
    return false;
  }
}

export function saveFocusAreasVisible(visible: boolean, storage?: StorageLike): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(FOCUS_AREAS_KEY, String(visible));
  } catch {
    // Preferences must never prevent the viewer from opening (private mode,
    // disabled storage, or a full quota).
  }
}

export function loadLoupeControlsAutoHide(storage?: StorageLike): boolean {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return false;
  try {
    return resolved.getItem(LOUPE_CONTROLS_AUTO_HIDE_KEY) === "true";
  } catch {
    return false;
  }
}

export function saveLoupeControlsAutoHide(enabled: boolean, storage?: StorageLike): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(LOUPE_CONTROLS_AUTO_HIDE_KEY, String(enabled));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function loadVideoControlsAutoHide(storage?: StorageLike): boolean {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    return resolved?.getItem(VIDEO_CONTROLS_AUTO_HIDE_KEY) !== "false";
  } catch {
    return true;
  }
}

export function saveVideoControlsAutoHide(enabled: boolean, storage?: StorageLike): void {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    resolved?.setItem(VIDEO_CONTROLS_AUTO_HIDE_KEY, String(enabled));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function normalizeVideoControlsOpacity(value: number): number {
  const { min, max, defaultValue } = VIDEO_CONTROLS_OPACITY;
  return Number.isFinite(value) ? Math.min(max, Math.max(min, Math.round(value))) : defaultValue;
}

export function loadVideoControlsOpacity(storage?: StorageLike): number {
  try {
    const stored = (storage ?? window.localStorage).getItem(VIDEO_CONTROLS_OPACITY_KEY);
    return stored?.trim() ? normalizeVideoControlsOpacity(Number(stored)) : VIDEO_CONTROLS_OPACITY.defaultValue;
  } catch {
    return VIDEO_CONTROLS_OPACITY.defaultValue;
  }
}

export function saveVideoControlsOpacity(value: number, storage?: StorageLike): void {
  try {
    (storage ?? window.localStorage).setItem(VIDEO_CONTROLS_OPACITY_KEY, String(normalizeVideoControlsOpacity(value)));
  } catch {
    // Keep the current session usable when storage is unavailable.
  }
}

export function loadLoupeWheelZoom(storage?: StorageLike): boolean {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    return resolved?.getItem(LOUPE_WHEEL_ZOOM_KEY) !== "false";
  } catch {
    return true;
  }
}

export function saveLoupeWheelZoom(enabled: boolean, storage?: StorageLike): void {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    resolved?.setItem(LOUPE_WHEEL_ZOOM_KEY, String(enabled));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

const LOUPE_ZOOM_SENSITIVITY_KEY = "oxyviewer.loupe-zoom-sensitivity.v1";
export const LOUPE_ZOOM_SENSITIVITY = { min: 50, max: 400, step: 25, defaultValue: 200 };

export function normalizeLoupeZoomSensitivity(value: number): number {
  const { min, max, step, defaultValue } = LOUPE_ZOOM_SENSITIVITY;
  if (!Number.isFinite(value)) return defaultValue;
  return Math.min(max, Math.max(min, Math.round(value / step) * step));
}

export function loadLoupeZoomSensitivity(storage?: StorageLike): number {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    const stored = resolved?.getItem(LOUPE_ZOOM_SENSITIVITY_KEY);
    return stored?.trim() ? normalizeLoupeZoomSensitivity(Number(stored)) : LOUPE_ZOOM_SENSITIVITY.defaultValue;
  } catch {
    return LOUPE_ZOOM_SENSITIVITY.defaultValue;
  }
}

export function saveLoupeZoomSensitivity(value: number, storage?: StorageLike): void {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    resolved?.setItem(LOUPE_ZOOM_SENSITIVITY_KEY, String(normalizeLoupeZoomSensitivity(value)));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function loadPeopleModuleVisible(storage?: StorageLike): boolean {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    return resolved?.getItem(PEOPLE_MODULE_VISIBLE_KEY) === "true";
  } catch {
    return false;
  }
}

export function savePeopleModuleVisible(visible: boolean, storage?: StorageLike): void {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    resolved?.setItem(PEOPLE_MODULE_VISIBLE_KEY, String(visible));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function loadAutoCheckUpdates(): boolean {
  try { return window.localStorage.getItem(AUTO_CHECK_UPDATES_KEY) !== "false"; }
  catch { return true; }
}

export function saveAutoCheckUpdates(enabled: boolean): void {
  try { window.localStorage.setItem(AUTO_CHECK_UPDATES_KEY, String(enabled)); }
  catch { /* The preference still applies for this session. */ }
}

export function loadUiFontScale(storage?: StorageLike): UiFontScale {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return 1;
  try {
    const stored = Number(resolved.getItem(UI_FONT_SCALE_KEY));
    if (stored === 0.85) return 0.8;
    if (stored === 1.15) return 1.25;
    if (stored === 2) return 1.75;
    return UI_FONT_SCALES.find((scale) => scale === stored) ?? 1;
  } catch {
    return 1;
  }
}

export function saveUiFontScale(scale: UiFontScale, storage?: StorageLike): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(UI_FONT_SCALE_KEY, String(scale));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}

export function loadLayoutSize(region: LayoutRegion, storage?: StorageLike): number {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return LAYOUT_SIZE_LIMITS[region].defaultValue;
  try {
    const stored = resolved.getItem(LAYOUT_SIZE_KEYS[region]);
    return stored === null
      ? LAYOUT_SIZE_LIMITS[region].defaultValue
      : clampLayoutSize(region, Number(stored));
  } catch {
    return LAYOUT_SIZE_LIMITS[region].defaultValue;
  }
}

export function saveLayoutSize(
  region: LayoutRegion,
  value: number,
  storage?: StorageLike,
): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(LAYOUT_SIZE_KEYS[region], String(clampLayoutSize(region, value)));
  } catch {
    // Layout preferences must never prevent the viewer from opening.
  }
}

export function loadMetadataVisibility(
  view: keyof typeof METADATA_VISIBILITY_KEYS,
  storage?: StorageLike,
): boolean {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return true;
  try {
    return resolved.getItem(METADATA_VISIBILITY_KEYS[view]) !== "false";
  } catch {
    return true;
  }
}

export function saveMetadataVisibility(
  view: keyof typeof METADATA_VISIBILITY_KEYS,
  visible: boolean,
  storage?: StorageLike,
): void {
  const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
  if (!resolved) return;
  try {
    resolved.setItem(METADATA_VISIBILITY_KEYS[view], String(visible));
  } catch {
    // Display preferences must never prevent the viewer from opening.
  }
}


export const MAX_FULL_PREDECODE_COUNT = FULL_NEIGHBORS.forward.length;
const FULL_PREDECODE_KEY = "oxyviewer.full-predecode-count.v1";

export function normalizeFullPredecodeCount(value: number): number {
  return Number.isFinite(value) ? Math.min(MAX_FULL_PREDECODE_COUNT, Math.max(0, Math.trunc(value))) : FULL_NEIGHBORS.defaultCount;
}

export function loadFullPredecodeCount(storage?: StorageLike): number {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    const stored = resolved?.getItem(FULL_PREDECODE_KEY);
    return stored == null ? FULL_NEIGHBORS.defaultCount : normalizeFullPredecodeCount(Number(stored));
  } catch {
    return FULL_NEIGHBORS.defaultCount;
  }
}

export function saveFullPredecodeCount(count: number, storage?: StorageLike): void {
  try {
    const resolved = storage ?? (typeof window === "undefined" ? undefined : window.localStorage);
    resolved?.setItem(FULL_PREDECODE_KEY, String(normalizeFullPredecodeCount(count)));
  } catch {
    // Preferences must never prevent the viewer from opening.
  }
}
