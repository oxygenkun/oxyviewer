import type { InputConfig } from "@/generated/contracts";
import { create } from "zustand";
import type { Locale } from "@/lib/i18n";
import {
  cloneShortcuts,
  cloneSlots,
  DEFAULT_SHORTCUTS,
  loadShortcuts,
  saveShortcuts,
  type ShortcutAction,
  type ShortcutBinding,
  type ShortcutBindings,
  type ShortcutSlot,
  type ShortcutSlots,
} from "@/lib/ui/shortcuts";
import {
  loadAutoCheckUpdates,
  loadFocusAreasVisible,
  loadFullPredecodeCount,
  saveFullPredecodeCount,
  normalizeFullPredecodeCount,
  loadLayoutSize,
  loadLoupeControlsAutoHide,
  loadVideoControlsAutoHide,
  loadVideoControlsOpacity,
  normalizeVideoControlsOpacity,
  loadLoupeWheelZoom,
  loadLoupeZoomSensitivity,
  loadMetadataVisibility,
  loadPeopleModuleVisible,
  loadThumbnailOrientations,
  loadUiFontScale,
  normalizeLoupeZoomSensitivity,
  saveAutoCheckUpdates,
  saveFocusAreasVisible,
  saveLayoutSize,
  saveLoupeControlsAutoHide,
  saveVideoControlsAutoHide,
  saveVideoControlsOpacity,
  saveLoupeWheelZoom,
  saveLoupeZoomSensitivity,
  saveMetadataVisibility,
  savePeopleModuleVisible,
  saveThumbnailOrientations,
  saveUiFontScale,
  type UiFontScale,
} from "@/lib/browse/workspacePersistence";
import type {
  AssetSort,
  AssetSearchScope,
  TagPresence,
  NavigatorPosition,
  SortDirection,
  ThumbnailOrientation,
  ViewMode,
} from "./types";

export type SidebarMode = "browse" | "tags" | "people";
type ViewSelection = Pick<WorkspaceState, "activeId" | "selectedIds" | "view">;

interface WorkspaceState {
  view: ViewMode;
  thumbnailOrientation: ThumbnailOrientation;
  thumbnailOrientations: Record<string, ThumbnailOrientation>;
  burstGroupingEnabled: boolean;
  selectedIds: string[];
  activeId?: string;
  inspectorOpen: boolean;
  leftPanelOpen: boolean;
  settingsOpen: boolean;
  autoCheckUpdates: boolean;
  setAutoCheckUpdates: (enabled: boolean) => void;
  peopleModuleVisible: boolean;
  sidebarMode: SidebarMode;
  inactiveSelection: ViewSelection;
  setPeopleModuleVisible: (visible: boolean) => void;
  setSidebarMode: (mode: SidebarMode) => void;
  settingsSection: SettingsSection;
  openSettings: (section?: SettingsSection) => void;
  locale: Locale;
  navigatorVisible: boolean;
  navigatorPosition: NavigatorPosition;
  displaySharpening: boolean;
  focusAreasVisible: boolean;
  gridMetadataVisible: boolean;
  loupeMetadataVisible: boolean;
  loupeControlsAutoHide: boolean;
  videoControlsAutoHide: boolean;
  videoControlsOpacity: number;
  loupeWheelZoom: boolean;
  loupeZoomSensitivity: number;
  uiFontScale: UiFontScale;
  fullPredecodeCount: number;
  setFullPredecodeCount: (count: number) => void;
  leftPanelWidth: number;
  inspectorWidth: number;
  filmstripHeight: number;
  search: string;
  searchScope: AssetSearchScope;
  tagIds: number[];
  tagMatch: "all" | "any";
  setTagIds: (ids: number[]) => void;
  setTagMatch: (mode: "all" | "any") => void;
  clearSearch: () => void;
  searchReset: number;
  tagPresence: TagPresence;
  minimumRating?: number;
  colorLabels: string[];
  pickLabels: string[];
  sort: AssetSort;
  direction: SortDirection;
  inputConfig?: InputConfig;
  shortcuts: ShortcutBindings;
  lastTagId?: number;
  setLastTagId: (tagId?: number) => void;
  setShortcut: (action: ShortcutAction, slot: ShortcutSlot, binding: ShortcutBinding | null) => void;
  resetShortcut: (action: ShortcutAction) => void;
  resetShortcuts: () => void;
  setView: (view: ViewMode) => void;
  setThumbnailOrientation: (orientation: ThumbnailOrientation, rootPath?: string) => void;
  restoreThumbnailOrientation: (rootPath?: string) => void;
  forgetThumbnailOrientation: (rootPath: string) => void;
  toggleBurstGrouping: () => void;
  select: (id: string, additive?: boolean) => void;
  selectRange: (orderedIds: readonly string[], id: string, additive?: boolean) => void;
  clearSelection: () => void;
  toggleInspector: () => void;
  toggleLeftPanel: () => void;
  toggleSettings: () => void;
  setSettingsSection: (section: SettingsSection) => void;
  setLocale: (locale: Locale) => void;
  setNavigatorVisible: (visible: boolean) => void;
  setNavigatorPosition: (position: NavigatorPosition) => void;
  setDisplaySharpening: (enabled: boolean) => void;
  setFocusAreasVisible: (visible: boolean) => void;
  setGridMetadataVisible: (visible: boolean) => void;
  setLoupeMetadataVisible: (visible: boolean) => void;
  setLoupeControlsAutoHide: (enabled: boolean) => void;
  setVideoControlsAutoHide: (enabled: boolean) => void;
  setVideoControlsOpacity: (value: number) => void;
  setLoupeWheelZoom: (enabled: boolean) => void;
  setLoupeZoomSensitivity: (value: number) => void;
  setUiFontScale: (scale: UiFontScale) => void;
  setLeftPanelWidth: (width: number) => void;
  setInspectorWidth: (width: number) => void;
  setFilmstripHeight: (height: number) => void;
  setSearch: (search: string) => void;
  setSort: (sort: AssetSort) => void;
  toggleDirection: () => void;
}

export type SettingsSection = "general" | "display" | "media" | "externalApps" | "shortcuts" | "about";

export const useWorkspaceStore = create<WorkspaceState>((set) => ({
  view: "grid",
  thumbnailOrientation: "landscape",
  thumbnailOrientations: loadThumbnailOrientations(),
  burstGroupingEnabled: false,
  selectedIds: [],
  inspectorOpen: true,
  leftPanelOpen: true,
  settingsOpen: false,
  autoCheckUpdates: loadAutoCheckUpdates(),
  setAutoCheckUpdates: (autoCheckUpdates) => {
    saveAutoCheckUpdates(autoCheckUpdates);
    set({ autoCheckUpdates });
  },
  peopleModuleVisible: loadPeopleModuleVisible(),
  sidebarMode: "browse",
  inactiveSelection: { view: "grid", selectedIds: [] },
  setPeopleModuleVisible: (peopleModuleVisible) => {
    savePeopleModuleVisible(peopleModuleVisible);
    set((state) => ({ peopleModuleVisible, sidebarMode: !peopleModuleVisible && state.sidebarMode === "people" ? "browse" : state.sidebarMode }));
  },
  setSidebarMode: (mode) => set((state) => {
    const sidebarMode = mode === "people" && !state.peopleModuleVisible ? "browse" : mode;
    if ((sidebarMode === "tags") === (state.sidebarMode === "tags")) return { sidebarMode };
    return {
      activeId: undefined,
      ...state.inactiveSelection,
      sidebarMode,
      inactiveSelection: { activeId: state.activeId, selectedIds: state.selectedIds, view: state.view },
    };
  }),
  settingsSection: "general",
  openSettings: (settingsSection = "general") => set({ settingsOpen: true, settingsSection }),
  locale: "zh-CN",
  navigatorVisible: true,
  navigatorPosition: "bottom-right",
  displaySharpening: true,
  focusAreasVisible: loadFocusAreasVisible(),
  gridMetadataVisible: loadMetadataVisibility("grid"),
  loupeMetadataVisible: loadMetadataVisibility("loupe"),
  loupeControlsAutoHide: loadLoupeControlsAutoHide(),
  videoControlsAutoHide: loadVideoControlsAutoHide(),
  videoControlsOpacity: loadVideoControlsOpacity(),
  loupeWheelZoom: loadLoupeWheelZoom(),
  loupeZoomSensitivity: loadLoupeZoomSensitivity(),
  uiFontScale: loadUiFontScale(),
  fullPredecodeCount: loadFullPredecodeCount(),
  setFullPredecodeCount: (count) => {
    const fullPredecodeCount = normalizeFullPredecodeCount(count);
    saveFullPredecodeCount(fullPredecodeCount);
    set({ fullPredecodeCount });
  },
  leftPanelWidth: loadLayoutSize("leftPanel"),
  inspectorWidth: loadLayoutSize("inspector"),
  filmstripHeight: loadLayoutSize("filmstrip"),
  search: "",
  searchScope: "folder",
  tagIds: [],
  tagMatch: "all",
  setTagIds: (tagIds) => set({ tagIds }),
  setTagMatch: (tagMatch) => set({ tagMatch }),
  searchReset: 0,
  clearSearch: () => set((state) => ({ search: "", tagIds: [], searchReset: state.searchReset + 1 })),
  tagPresence: "all",
  colorLabels: [],
  pickLabels: [],
  sort: "name",
  direction: "ascending",
  shortcuts: loadShortcuts(),
  setLastTagId: (lastTagId) => set({ lastTagId }),
  setShortcut: (action, slot, binding) =>
    set((state) => {
      const slots: ShortcutSlots = [...state.shortcuts[action]];
      slots[slot] = binding;
      const shortcuts = { ...state.shortcuts, [action]: slots };
      saveShortcuts(shortcuts);
      return { shortcuts };
    }),
  resetShortcut: (action) =>
    set((state) => {
      const shortcuts = { ...state.shortcuts, [action]: cloneSlots(DEFAULT_SHORTCUTS[action]) };
      saveShortcuts(shortcuts);
      return { shortcuts };
    }),
  resetShortcuts: () => {
    const shortcuts = cloneShortcuts();
    saveShortcuts(shortcuts);
    set({ shortcuts });
  },
  setView: (view) => set({ view }),
  setThumbnailOrientation: (thumbnailOrientation, rootPath) =>
    set((state) => {
      if (!rootPath) return { thumbnailOrientation };
      const thumbnailOrientations = { ...state.thumbnailOrientations, [rootPath]: thumbnailOrientation };
      saveThumbnailOrientations(thumbnailOrientations);
      return { thumbnailOrientation, thumbnailOrientations };
    }),
  restoreThumbnailOrientation: (rootPath) =>
    set((state) => {
      const thumbnailOrientation = rootPath ? state.thumbnailOrientations[rootPath] : undefined;
      return thumbnailOrientation ? { thumbnailOrientation } : state;
    }),
  forgetThumbnailOrientation: (rootPath) =>
    set((state) => {
      if (!(rootPath in state.thumbnailOrientations)) return state;
      const thumbnailOrientations = { ...state.thumbnailOrientations };
      delete thumbnailOrientations[rootPath];
      saveThumbnailOrientations(thumbnailOrientations);
      return { thumbnailOrientations };
    }),
  toggleBurstGrouping: () => set((state) => ({ burstGroupingEnabled: !state.burstGroupingEnabled })),
  select: (id, additive = false) =>
    set((state) => {
      if (!additive) return { selectedIds: [id], activeId: id };
      if (!state.selectedIds.includes(id)) {
        return { selectedIds: [...state.selectedIds, id], activeId: id };
      }
      const selectedIds = state.selectedIds.filter((selected) => selected !== id);
      return { selectedIds, activeId: selectedIds.at(-1) };
    }),
  selectRange: (orderedIds, id, additive = false) =>
    set((state) => {
      const anchorIndex = state.activeId ? orderedIds.indexOf(state.activeId) : -1;
      const targetIndex = orderedIds.indexOf(id);
      if (anchorIndex < 0 || targetIndex < 0) return { selectedIds: [id], activeId: id };
      const start = Math.min(anchorIndex, targetIndex);
      const end = Math.max(anchorIndex, targetIndex);
      const range = orderedIds.slice(start, end + 1);
      const selectedIds = additive
        ? [...state.selectedIds, ...range.filter((candidate) => !state.selectedIds.includes(candidate))]
        : [...range];
      return { selectedIds, activeId: id };
    }),
  clearSelection: () => set({ selectedIds: [], activeId: undefined }),
  toggleInspector: () => set((state) => ({ inspectorOpen: !state.inspectorOpen })),
  toggleLeftPanel: () => set((state) => ({ leftPanelOpen: !state.leftPanelOpen })),
  toggleSettings: () => set((state) => ({ settingsOpen: !state.settingsOpen, settingsSection: "general" })),
  setSettingsSection: (settingsSection) => set({ settingsSection }),
  setLocale: (locale) => set({ locale }),
  setNavigatorVisible: (navigatorVisible) => set({ navigatorVisible }),
  setNavigatorPosition: (navigatorPosition) => set({ navigatorPosition }),
  setDisplaySharpening: (displaySharpening) => set({ displaySharpening }),
  setFocusAreasVisible: (focusAreasVisible) => {
    saveFocusAreasVisible(focusAreasVisible);
    set({ focusAreasVisible });
  },
  setGridMetadataVisible: (gridMetadataVisible) => {
    saveMetadataVisibility("grid", gridMetadataVisible);
    set({ gridMetadataVisible });
  },
  setLoupeMetadataVisible: (loupeMetadataVisible) => {
    saveMetadataVisibility("loupe", loupeMetadataVisible);
    set({ loupeMetadataVisible });
  },
  setLoupeControlsAutoHide: (loupeControlsAutoHide) => {
    saveLoupeControlsAutoHide(loupeControlsAutoHide);
    set({ loupeControlsAutoHide });
  },
  setVideoControlsAutoHide: (videoControlsAutoHide) => {
    saveVideoControlsAutoHide(videoControlsAutoHide);
    set({ videoControlsAutoHide });
  },
  setVideoControlsOpacity: (value) => {
    const videoControlsOpacity = normalizeVideoControlsOpacity(value);
    saveVideoControlsOpacity(videoControlsOpacity);
    set({ videoControlsOpacity });
  },
  setLoupeWheelZoom: (loupeWheelZoom) => {
    saveLoupeWheelZoom(loupeWheelZoom);
    set({ loupeWheelZoom });
  },
  setLoupeZoomSensitivity: (value) => {
    const loupeZoomSensitivity = normalizeLoupeZoomSensitivity(value);
    saveLoupeZoomSensitivity(loupeZoomSensitivity);
    set({ loupeZoomSensitivity });
  },
  setUiFontScale: (uiFontScale) => {
    saveUiFontScale(uiFontScale);
    set({ uiFontScale });
  },
  setLeftPanelWidth: (leftPanelWidth) => {
    saveLayoutSize("leftPanel", leftPanelWidth);
    set({ leftPanelWidth });
  },
  setInspectorWidth: (inspectorWidth) => {
    saveLayoutSize("inspector", inspectorWidth);
    set({ inspectorWidth });
  },
  setFilmstripHeight: (filmstripHeight) => {
    saveLayoutSize("filmstrip", filmstripHeight);
    set({ filmstripHeight });
  },
  setSearch: (search) => set({ search }),
  setSort: (sort) => set({ sort }),
  toggleDirection: () =>
    set((state) => ({
      direction: state.direction === "ascending" ? "descending" : "ascending",
    })),
}));
