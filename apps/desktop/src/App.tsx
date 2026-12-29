import { TagDeletionToasts } from "@/components/overlay/TagDeletionToasts";
import { Toast } from "@/components/overlay/Toast";
import { cancelPendingTagDeletions } from "@/lib/assets/tagDeletion";
import { useEmptyWorkspaceCommands } from "@/lib/hooks/useViewerCommands";
import { useDeferredDeletion } from "@/lib/hooks/useDeferredDeletion";
import "@/components/overlay/Toast.css";
import { GlobalPeoplePanel } from "@/components/people/GlobalPeoplePanel";
import { PeopleLibrary } from "@/components/people/PeopleLibrary";
import { resolvePersonFolder } from "@/lib/browse/openPersonFolder";
import { GlobalPeopleContext, useGlobalPeople } from "@/components/people/GlobalPeopleContext";
import type { PersonTupleFilter } from "@/types";
import type { RootRelocationPlan } from "@/types";
import { useInfiniteQuery, useMutation, useQuery, useQueryClient, type InfiniteData } from "@tanstack/react-query";
import { Aperture, CircleAlert, FolderPlus, Layers2, RectangleHorizontal, RectangleVertical, SearchX } from "lucide-react";
import { useCallback, useDeferredValue, useEffect, useLayoutEffect, useMemo, useRef, useState, type CSSProperties } from "react";
import { AssetBrowser, type GridPosition } from "@/components/browsing/AssetBrowser";
import { BackgroundPreviewPreloader } from "@/components/loupe/BackgroundPreviewPreloader";
import { ImportOverlay } from "@/components/overlay/ImportOverlay";
import { Inspector } from "@/components/inspector/Inspector";
import { PerfHarness } from "@/components/common/PerfHarness";
import { SettingsPanel } from "@/components/settings/SettingsPanel";
import { TagBrowseSidebar, TagWorkspaceToolbar } from "@/components/browsing/TagBrowseControls";
import { useTagBrowse } from "@/lib/hooks/useTagBrowse";
import { Sidebar } from "@/components/browsing/Sidebar";
import { ResizeHandle } from "@/components/browsing/ResizeHandle";
import { SearchFeedback } from "@/components/browsing/WorkspaceSearch";
import { Toolbar } from "@/components/browsing/Toolbar";
import { Button } from "@/components/ui/Button";
import { FolderGuide, type GuideStep } from "@/components/browsing/FolderGuide";
import { FolderMigrationStatus } from "@/components/browsing/FolderMigrationStatus";
import { Dialog } from "@/components/ui/Dialog";
import dialogActions from "@/components/overlay/ConfirmTrashDialog.module.css";
import type { FolderMigrationStatus as Migration } from "@/generated/contracts";
import {
  addLibraryRoot,
  checkLibraryRoot,
  relocateLibraryRoot,
  chooseFolder,
  copyText,
  isTauri,
  listAssets,
  listLibraryRoots,
  listFolderMigrations,
  mapFolderMigrationSelection,
  openFolder,
  openInFileManager,
  openAssetWithApplication,
  openAssetWithSystemDialog,
  onDirectoryTreeUpdated,
  onDirectoryBrowseProgress,
  onLibraryDirectoryIndexUpdated,
  onLibraryDirectoryIndexFailed,
  onLibraryIndexUpdated,
  onImageProjectionUpdated,
  onMetadataProjectionUpdated,
  onAssetTagsUpdated,
  refreshDirectory,
  retrySearchIndex,
  requestMetadata,
  removeLibraryRoot,
  restoreFolderMigrationSource,
  reorderLibraryRoots,
  setActiveDirectory,
  setMediaSelection,
  setTagDisplayDirectory,
  startFolderMigration,
  stopWarmingTags,
  warmTagDirectory,
  deletePaths,
} from "@/lib/api";
import { filterAndSortAssets } from "@/lib/assets/assetFiltering";
import { recordBrowseTiming } from "@/lib/diagnostics/browseDiagnostics";
import { firstBrowseCursor, nextBrowseCursor } from "@/lib/browse/browsePagination";
import { directoryRefreshes, removeAssetFromInfiniteData } from "@/lib/browse/assetQueryCache";
import { useViewportAssets } from "@/lib/hooks/useViewportAssets";
import { useBackgroundAssetPagination } from "@/lib/hooks/useBackgroundAssetPagination";
import { useStartupUpdateCheck } from "@/lib/hooks/useReleaseUpdates";
import { useSidecarMetadata } from "@/lib/hooks/useSidecarMetadata";
import { refreshImportedTagQueries } from "@/lib/assets/tagActions";
import { insertRestoredFolder, mergeFolderRestoreStates, replaceFolderRestoreFailure, restoreFoldersProgressively, type FolderRestoreState } from "@/lib/browse/folderRestoration";
import {
  applyEntryFailure,
  applyEntryOpened,
  applyEntryRetried,
  attachImportRoot,
  applyIndexCompleted,
  applyIndexFailed,
  beginFolderImport,
  dismissFolderImport,
  failFolderImport,
  failedImportEntries,
  folderImportSummary,
  IDLE_FOLDER_IMPORT,
  type FolderImportState,
} from "@/lib/browse/folderImport";
import { folderImportNotice } from "@/lib/browse/folderImportNotice";
import { useFolderDrop } from "@/lib/hooks/useFolderDrop";
import { activeAssetOrdinal, focusRestoreAction, replacementAssetIdAfterRemovals } from "@/lib/assets/assetViewPosition";
import { setBrowserImageResourceScope } from "@/lib/cache/browserImageCache";
import { acceptDirectoryTreeSnapshot } from "@/lib/projection/directoryTreeProjection";
import { acceptImageProjection, invalidateImageAsset, invalidateImageDirectory } from "@/lib/projection/imageProjection";
import {
  queueMetadataProjection,
  acceptMetadataProjections,
  invalidateMetadataAsset,
  invalidateMetadataDirectory,
  projectAssetMetadata,
  useMetadataProjectionStore,
} from "@/lib/projection/metadataProjection";
import { isSameOrDescendantPath, parentFolderPath, relativeFolderPath } from "@/lib/browse/folderPaths";
import { migrationInProgress, remapMigratedPath, remapMigratedWorkspace } from "@/lib/browse/folderMigration";
import { translate } from "@/lib/i18n";
import { LAYOUT_SIZE_LIMITS, maxInspectorWidth } from "@/lib/ui/layoutSizing";
import {
  mergeVisibleFolderOrder,
  sortFolderSessions,
  type FolderSort,
} from "@/lib/browse/folderOrdering";
import {
  loadFolderOnboarding,
  saveFolderOnboarding,
  loadWorkspace,
  loadFolderFailures,
  saveFolderFailures,
  recoverMissingCurrentDirectory,
  saveWorkspace,
  type WorkspaceSnapshot,
} from "@/lib/browse/workspacePersistence";
import { useWorkspaceStore } from "./store";
import type { AssetQuery, AssetSummary, DirectoryBrowseProgress, DirectorySummary, DirectoryTreeSnapshot, FolderSession, MetadataProjection, Page, PerfScenario, TagBrowseFolder } from "./types";

const NO_METADATA_RECORDS: Record<string, MetadataProjection> = {};

/** One status-bar message; the app's single place for transient feedback. */
interface StatusNotice {
  kind: "error" | "status";
  message: string;
  detail?: string;
  /** Offers the retry action for every failed import row. */
  retry?: boolean;
}

/** How long a clean import result stays in the status bar. */
const IMPORT_NOTICE_MS = 6000;
const NEXT_GUIDE_STEP = { folder: "grid", grid: "loupe", loupe: "inspector", inspector: "done" } as const;

import { Loupe } from "@/components/loupe/Loupe";
import { openVideo, closeVideo, nativeVideoSupported } from "@/lib/api";

export function App({ perfScenario }: { perfScenario?: PerfScenario }) {
  useStartupUpdateCheck(isTauri() && !perfScenario);
  const [workspace, setWorkspace] = useState<WorkspaceSnapshot>(() => perfScenario ? { currentDirectories: {} } : loadWorkspace());
  const [browseProgress, setBrowseProgress] = useState<DirectoryBrowseProgress>();
  const retiredRoots = useRef(new Set<string>());
  const [recoveryNotice, setRecoveryNotice] = useState<string>();
  const [migrationRequest, setMigrationRequest] = useState<{
    sessionId: string; source: string; destinationParent: string; name: string;
  }>();
  const [startingMigration, setStartingMigration] = useState(false);
  const [restoreMigration, setRestoreMigration] = useState<Migration>();
  const restoreMigrationCancel = useRef<HTMLButtonElement>(null);
  const [migrationFocus, setMigrationFocus] = useState<string>();
  const applyingMigration = useRef<string | undefined>(undefined);
  const [folderRestoreStates, setFolderRestoreStates] = useState<FolderRestoreState[]>(() => perfScenario ? [] : loadFolderFailures());
  const [folderImport, setFolderImport] = useState<FolderImportState>(IDLE_FOLDER_IMPORT);
  const [onboarding, setOnboarding] = useState(() => loadFolderOnboarding());
  const [error, setError] = useState<string>();
  const [videoId, setVideoId] = useState<number>();
  const openingVideo = useRef(false);
  const chooseVideo = useCallback(async (launchOnly = false) => {
    if (openingVideo.current) return;
    openingVideo.current = true;
    try {
      const id = await openVideo(launchOnly);
      if (id != null) setVideoId(id);
    } catch (reason) { setError(String(reason)); }
    finally { openingVideo.current = false; }
  }, []);
  useEffect(() => {
    if (nativeVideoSupported()) void chooseVideo(true);
  }, [chooseVideo]);
  const [folderReveal, setFolderReveal] = useState<{ sessionId: string; path: string }>();
  const [browsePhotoLocation, setBrowsePhotoLocation] = useState<{
    sessionId: string; directory: string; photo: AssetSummary;
  }>();
  const locateRequest = useRef(0);
  const [tupleSelections, setTupleSelections] = useState<Record<string, PersonTupleFilter | undefined>>({});
  const [isRefreshing, setIsRefreshing] = useState(false);
  const [noticeExpanded, setNoticeExpanded] = useState(false);
  const [loupeStatusTarget, setLoupeStatusTarget] = useState<HTMLSpanElement | null>(null);
  const queryClient = useQueryClient();
  const folderMigrations = useQuery({
    queryKey: ["folder-migrations"],
    queryFn: listFolderMigrations,
    enabled: isTauri() && !perfScenario,
    refetchInterval: (query) => query.state.data?.some(migrationInProgress) ? 600 : false,
  });
  const migrationRecords = folderMigrations.data;
  const migrationBusy = startingMigration || Boolean(migrationRecords?.some(migrationInProgress));
  const {
    peopleModuleVisible, sidebarMode, setSidebarMode, setView, inputConfig, openSettings,
    view, thumbnailOrientation, burstGroupingEnabled, activeId, selectedIds, inspectorOpen, leftPanelOpen, settingsOpen, locale,
    search, searchScope, tagIds, tagMatch, clearSearch, tagPresence, minimumRating, colorLabels, pickLabels, sort, direction, clearSelection, select, setThumbnailOrientation, restoreThumbnailOrientation, forgetThumbnailOrientation, toggleBurstGrouping, toggleSettings,
    leftPanelWidth, inspectorWidth, setLeftPanelWidth, setInspectorWidth, uiFontScale,
  } = useWorkspaceStore();
  const peopleMode = sidebarMode === "people";
  const tagsMode = sidebarMode === "tags";
  const gridPositions = useRef(new Map<string, GridPosition>());
  const appShellRef = useRef<HTMLDivElement>(null);
  const [appShellWidth, setAppShellWidth] = useState(0);
  const activeDirectoryNoticeRef = useRef<string | undefined>(undefined);
  const directoryNoticeQueue = useRef(Promise.resolve());
  const [mediaDirectoryNotice, setMediaDirectoryNotice] = useState<string>();
  const [tagDisplayError, setTagDisplayError] = useState<string>();
  const filteredFocusRef = useRef<string | undefined>(undefined);
  const t = useCallback((key: Parameters<typeof translate>[1]) => translate(locale, key), [locale]);

  useLayoutEffect(() => {
    document.documentElement.style.fontSize = `${uiFontScale * 100}%`;
    return () => {
      document.documentElement.style.removeProperty("font-size");
    };
  }, [uiFontScale]);

  useLayoutEffect(() => {
    const shell = appShellRef.current;
    if (!shell) return;
    const updateWidth = () => setAppShellWidth(shell.clientWidth);
    updateWidth();
    const observer = new ResizeObserver(updateWidth);
    observer.observe(shell);
    return () => observer.disconnect();
  }, [videoId]);

  const inspectorMax = maxInspectorWidth(appShellWidth, leftPanelOpen ? leftPanelWidth : 0);
  const displayedInspectorWidth = Math.min(inspectorWidth, inspectorMax);

  const foldersQuery = useQuery({
    queryKey: ["open-folders"],
    queryFn: async () => {
      const started = performance.now();
      const roots = await listLibraryRoots();
      recordBrowseTiming("workspace-roots", { elapsedMs: performance.now() - started, count: roots.length });
      await restoreFoldersProgressively(roots, workspace.activeRoot, openFolder, (session) => {
        if (retiredRoots.current.has(session.rootPath)) return;
        recordBrowseTiming("workspace-root-ready", { root: session.rootPath, elapsedMs: performance.now() - started });
        queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
          insertRestoredFolder(current, session, roots));
      }, states => setFolderRestoreStates(current => mergeFolderRestoreStates(current,
        states.filter(state => !retiredRoots.current.has(state.rootPath)))), checkLibraryRoot);
      // Do not replay completed results: users may have removed a ready root.
      return queryClient.getQueryData<FolderSession[]>(["open-folders"]) ?? [];
    },
    retry: false,
    // The perf harness opens its scenario folder explicitly; restoring library
    // roots would add noise from previously recorded runs.
    enabled: !perfScenario,
    staleTime: Infinity,
  });
  const sessions = foldersQuery.data ?? [];
  const folderSort = workspace.folderSort ?? "import";
  const folderDragEnabled = workspace.folderDragEnabled ?? false;
  const sortedSessions = useMemo(
    () => sortFolderSessions(sessions, folderSort, locale),
    [folderSort, locale, sessions],
  );
  const activeRootRestoring = folderRestoreStates.some((state) =>
    state.rootPath === workspace.activeRoot && state.status === "restoring");
  const restoringFolders = foldersQuery.isLoading || folderRestoreStates.some((state) =>
    state.status === "restoring" || state.checking);
  const activeSession = sessions.find((item) => item.rootPath === workspace.activeRoot) ??
    (activeRootRestoring ? undefined : sortedSessions[0]);
  const activeRootPath = activeSession?.rootPath;
  useEffect(() => {
    if (folderMigrations.isLoading || migrationRecords?.some(record =>
      record.switched && Number(record.id) > (workspace.lastFolderMigration ?? 0)
      && workspace.activeRoot === record.source)) return;
    if (activeSession && activeSession.rootPath !== workspace.activeRoot) {
      setWorkspace((current) => ({ ...current, activeRoot: activeSession.rootPath }));
    }
  }, [activeSession, folderMigrations.isLoading, migrationRecords, workspace.activeRoot, workspace.lastFolderMigration]);
  useLayoutEffect(() => {
    restoreThumbnailOrientation(activeRootPath);
  }, [activeRootPath, restoreThumbnailOrientation]);
  const currentPath = activeSession
    ? workspace.currentDirectories[activeSession.rootPath] ?? activeSession.rootPath
    : undefined;
  const filename = search.trim();
  const searching = Boolean(filename || tagIds.length);
  const activeScope = sidebarMode === "browse" && searching ? searchScope : "folder";
  const waitingForBrowseMedia = !tagsMode && Boolean(activeSession && currentPath && (
    mediaDirectoryNotice?.startsWith("tags\0") ||
    activeScope !== "folder" && mediaDirectoryNotice !== `${activeSession.id}\0${currentPath}\0${activeScope}`
  ));
  const tupleFilter = peopleMode && currentPath ? tupleSelections[currentPath] : undefined;
  const setTupleFilter = (filter?:PersonTupleFilter) => { if(currentPath)setTupleSelections(old=>({...old,[currentPath]:filter})); };
  const globalPeople = useGlobalPeople(currentPath,peopleMode,tupleFilter,setTupleFilter);
  const browseTarget = useRef({ sessionId: activeSession?.id, directory: currentPath });
  browseTarget.current = { sessionId: activeSession?.id, directory: currentPath };
  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    const refreshes = directoryRefreshes(queryClient);
    void onDirectoryBrowseProgress((progress) => {
      if (disposed) return;
      recordBrowseTiming("native-browse", { ...progress });
      if (progress.stage === "updated") {
        refreshes.accept(progress);
        return;
      }
      if (progress.sessionId === browseTarget.current.sessionId && progress.directory === browseTarget.current.directory) {
        setBrowseProgress(progress);
      }
    }).then((dispose) => { if (disposed) dispose(); else unlisten = dispose; });
    return () => { disposed = true; refreshes.dispose(); unlisten?.(); };
  }, [queryClient]);

  useEffect(() => {
    if (!tagsMode && activeSession && currentPath) {
      setBrowserImageResourceScope(`${activeSession.id}\0${currentPath}`);
    }
  }, [activeSession, currentPath, tagsMode]);

  const queueDirectoryNotice = useCallback((requested: string, operation: () => Promise<void>) => {
    // An acknowledged older intent must never overwrite the native media
    // directory after a rapid navigation or switch between modes.
    const next = directoryNoticeQueue.current.catch(() => undefined).then(async () => {
      if (activeDirectoryNoticeRef.current !== requested) return;
      await operation();
      if (activeDirectoryNoticeRef.current === requested) setMediaDirectoryNotice(requested);
    });
    directoryNoticeQueue.current = next;
    return next;
  }, []);

  const notifyActiveDirectory = useCallback((session: FolderSession, path: string) => {
    const noticeKey = `${session.id}\0${path}\0${activeScope}`;
    if (activeDirectoryNoticeRef.current === noticeKey) return;
    activeDirectoryNoticeRef.current = noticeKey;
    void queueDirectoryNotice(noticeKey, () => setActiveDirectory(session.id, path, activeScope)).catch((cause) => {
      if (activeDirectoryNoticeRef.current === noticeKey) {
        activeDirectoryNoticeRef.current = undefined;
        if (activeScope !== "folder") {
          setError(String(cause));
          useWorkspaceStore.setState({ searchScope: "folder" });
        }
        setWorkspace((current) =>
          recoverMissingCurrentDirectory(current, session.rootPath, path)
        );
      }
      if (__OXY_DEBUG__) console.warn("Active directory no longer exists", cause);
    });
  }, [activeScope, queueDirectoryNotice]);

  useEffect(() => { if (!perfScenario) saveWorkspace(workspace); }, [perfScenario, workspace]);
  useEffect(() => { if (!perfScenario) saveFolderFailures(folderRestoreStates); }, [folderRestoreStates, perfScenario]);

  useEffect(() => {
    if (!tagsMode && activeSession && currentPath) notifyActiveDirectory(activeSession, currentPath);
  }, [activeSession?.id, currentPath, notifyActiveDirectory, tagsMode]);

  // An index event may precede publication of its session in open-folders.
  // Match by registered root without disturbing folder snapshots or previews.
  const invalidateSearch = useCallback((rootPath: string, includePhotos: boolean) => Promise.all([
    queryClient.invalidateQueries({
      queryKey: ["directory-search"],
      predicate: query => query.meta?.rootPath === rootPath,
    }),
    includePhotos && queryClient.invalidateQueries({
      queryKey: ["assets"],
      predicate: query => query.meta?.searchRoot === rootPath,
    }),
  ]), [queryClient]);
  const retrySearch = useCallback(async (session: FolderSession) => {
    await retrySearchIndex(session.id);
    await invalidateSearch(session.rootPath, true);
  }, [invalidateSearch]);
  const searchRetry = useMutation({
    mutationKey: ["retry-search", activeSession?.id],
    mutationFn: retrySearch,
  });
  useEffect(() => {
    const listeners: (() => void)[] = [];
    let disposed = false;
    const subscriptions = [
      onLibraryDirectoryIndexUpdated(({ rootPath }) => { void invalidateSearch(rootPath, false); }),
      onLibraryDirectoryIndexFailed((update) => {
        const message = translate(useWorkspaceStore.getState().locale, "importIndexFailed");
        setFolderImport(state => applyIndexFailed(state, update.rootPath, message));
        void invalidateSearch(update.rootPath, true);
      }),
      onLibraryIndexUpdated((update) => {
        setFolderImport(state => applyIndexCompleted(state, update));
        void invalidateSearch(update.rootPath, true);
      }),
    ];
    for (const subscription of subscriptions) {
      void subscription.then(dispose => {
        if (disposed) dispose();
        else listeners.push(dispose);
      });
    }
    return () => {
      disposed = true;
      listeners.forEach(dispose => dispose());
    };
  }, [invalidateSearch]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onDirectoryTreeUpdated((snapshot) => {
      queryClient.setQueryData<DirectoryTreeSnapshot>(
        ["directory-tree", snapshot.sessionId],
        (current) => acceptDirectoryTreeSnapshot(current, snapshot),
      );
    }).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, [queryClient]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onMetadataProjectionUpdated(queueMetadataProjection).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  useEffect(() => {
    let disposed = false;
    let unlisten: (() => void) | undefined;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const paths = new Set<string>();
    void onAssetTagsUpdated((path) => {
      if (disposed) return;
      paths.add(path ?? "");
      if (timer !== undefined) return;
      timer = setTimeout(() => {
        timer = undefined;
        const imported = new Set(paths);
        paths.clear();
        void refreshImportedTagQueries(queryClient, imported);
      }, 100);
    }).then((dispose) => { if (disposed) dispose(); else unlisten = dispose; });
    return () => { disposed = true; clearTimeout(timer); unlisten?.(); };
  }, [queryClient]);

  useEffect(() => {
    let unlisten: (() => void) | undefined;
    let disposed = false;
    void onImageProjectionUpdated(acceptImageProjection).then((dispose) => {
      if (disposed) dispose();
      else unlisten = dispose;
    });
    return () => {
      disposed = true;
      unlisten?.();
    };
  }, []);

  const [videosOnly, setVideosOnly] = useState(false);
  const query = useMemo<AssetQuery>(() => ({
    ...(videosOnly ? { kind: "video" as const } : {}),
    personTupleFilter: tupleFilter,
    search: filename || undefined,
    searchScope: activeScope,
    tagIds: tagIds.length ? tagIds : undefined,
    tagMatch,
    tagPresence,
    minimumRating,
    colorLabels: colorLabels.length ? colorLabels : undefined,
    pickLabels: pickLabels.length ? pickLabels : undefined,
    sort,
    direction,
    pageSize: 250,
  }), [tupleFilter, videosOnly, tagPresence, colorLabels, direction, minimumRating, pickLabels, filename, activeScope, sort, tagIds, tagMatch]);
  const metadataFiltersActive = Boolean(tagPresence !== "all" || minimumRating || colorLabels.length || pickLabels.length);
  if (metadataFiltersActive && activeId) filteredFocusRef.current = activeId;
  const filteredFocusRestoreId = metadataFiltersActive ? undefined : filteredFocusRef.current;
  const progressivelyFilterMetadata = Boolean(!tupleFilter && !searching && (minimumRating || colorLabels.length || pickLabels.length));
  const metadataRecords = useMetadataProjectionStore((state) => progressivelyFilterMetadata ? state.records : NO_METADATA_RECORDS);
  const shouldPreloadFilteredAssets = Boolean(videosOnly || searching || metadataFiltersActive);
  const preloadQuery = useMemo<AssetQuery>(() => ({
    sort: "name",
    direction: "ascending",
    pageSize: 250,
  }), []);
  const progressiveMetadataBatchQuery = useMemo<AssetQuery>(() => ({
    ...preloadQuery,
    tagPresence,
    pageSize: 32,
  }), [preloadQuery, tagPresence]);

  const assetsQuery = useInfiniteQuery({
    queryKey: ["assets", activeSession?.id, currentPath, query],
    queryFn: ({ pageParam }) => listAssets(activeSession!.id, currentPath!, query, pageParam.offset, pageParam.snapshotRevision),
    initialPageParam: firstBrowseCursor,
    getNextPageParam: (page: Page<AssetSummary>) => nextBrowseCursor(page),
    meta: { searchRoot: activeScope === "folder" ? undefined : activeRootPath },
    refetchInterval: state => state.state.data?.pages[0]?.searchStatus === "indexing" ? 2000 : false,
    // An inactive filtered query can outlive the bounded native search cache.
    gcTime: shouldPreloadFilteredAssets || tupleFilter ? 0 : undefined,
    enabled: Boolean(!tagsMode && activeSession && currentPath && !progressivelyFilterMetadata),
    staleTime: Infinity,
  });
  const progressiveMetadataQuery = useInfiniteQuery({
    queryKey: ["progressive-metadata-assets", activeSession?.id, currentPath, progressiveMetadataBatchQuery],
    gcTime: tagPresence !== "all" ? 0 : undefined,
    queryFn: async ({ pageParam }) => {
      const page = await listAssets(
        activeSession!.id,
        currentPath!,
        progressiveMetadataBatchQuery,
        pageParam.offset,
        pageParam.snapshotRevision,
      );
      const photos = page.items.filter(asset => asset.kind !== "video");
      const snapshots = photos.length ? await requestMetadata(photos.map(asset => asset.path), "filter") : [];
      acceptMetadataProjections(snapshots);
      return page;
    },
    initialPageParam: firstBrowseCursor,
    getNextPageParam: nextBrowseCursor,
    enabled: Boolean(!tagsMode && !waitingForBrowseMedia && progressivelyFilterMetadata && activeSession && currentPath),
    staleTime: Infinity,
  });
  // Tag presence is applied before paging. Only unfiltered metadata batches
  // contain every file in the folder. Finish finding matches before warming the rest.
  const reuseMetadataPages = progressivelyFilterMetadata && tagPresence === "all";
  const preloadDirectory = !tagsMode && shouldPreloadFilteredAssets && !reuseMetadataPages &&
    (progressivelyFilterMetadata
      ? progressiveMetadataQuery.isSuccess && !progressiveMetadataQuery.hasNextPage
      : !assetsQuery.isLoading);
  const preloadAssetsQuery = useInfiniteQuery({
    queryKey: ["preload-assets", activeSession?.id, currentPath],
    queryFn: ({ pageParam }) => listAssets(
      activeSession!.id,
      currentPath!,
      preloadQuery,
      pageParam.offset,
      pageParam.snapshotRevision,
    ),
    initialPageParam: firstBrowseCursor,
    getNextPageParam: nextBrowseCursor,
    enabled: Boolean(preloadDirectory && activeSession && currentPath),
    staleTime: Infinity,
  });
  const resultScope = JSON.stringify([activeSession?.id, currentPath, query]);
  const [lastResult, setLastResult] = useState<{ scope: string; data: typeof assetsQuery.data }>();
  useEffect(() => {
    if (assetsQuery.data) setLastResult({ scope: resultScope, data: assetsQuery.data });
  }, [assetsQuery.data, resultScope]);
  const resultData = assetsQuery.data ?? (lastResult?.scope === resultScope ? lastResult.data : undefined);
  const sequentialPages = useMemo(() => resultData?.pages.map(page => page.items) ?? [], [resultData]);
  const sequentialAssets = useMemo(
    () => ([] as AssetSummary[]).concat(...sequentialPages),
    [sequentialPages],
  );
  const progressivelyEnrichedAssets = useMemo(
    () => progressiveMetadataQuery.data?.pages.flatMap((page) =>
      page.items.map((asset) => projectAssetMetadata(asset, metadataRecords[asset.path]))) ?? [],
    [metadataRecords, progressiveMetadataQuery.data],
  );
  const metadataProjectionPending = progressivelyEnrichedAssets.some((asset) => {
    if (asset.kind === "video") return false;
    const projection = metadataRecords[asset.path];
    return !projection || projection.status === "loading";
  });
  const deletion = useDeferredDeletion();
  const firstPage = resultData?.pages[0];
  const searchStatus = firstPage?.searchStatus;
  const partialSearch = searchStatus === "indexing" || searchStatus === "failed";
  const viewport = useViewportAssets({
    enabled: sidebarMode === "browse" && !burstGroupingEnabled && !shouldPreloadFilteredAssets && !tupleFilter,
    sessionId: activeSession?.id, directory: currentPath, query,
    revision: firstPage?.snapshotRevision, total: firstPage?.total ?? 0,
    prefix: sequentialAssets, fetchingNext: assetsQuery.isFetchingNextPage,
    hidden: deletion.hiddenPaths, selectedIds,
  });
  const cheapAssets = viewport?.loaded ?? sequentialAssets;
  const tagBrowse = useTagBrowse({ enabled: tagsMode, activeId, inLoupe: view === "loupe", hiddenPaths: deletion.hiddenPaths });
  const tagRoot = tagBrowse.root;
  const tagDirectory = tagBrowse.directory;
  const tagSession = sessions.find((session) => session.rootPath === tagRoot);
  const tagNotice = tagsMode && tagRoot && tagDirectory ? `tags\0${tagRoot}\0${tagDirectory}` : undefined;
  const tagMediaReady = !tagNotice || tagNotice === mediaDirectoryNotice;
  const activateTagMedia = useCallback(() => {
    if (!tagsMode) return;
    const notice = tagNotice ?? "tags";
    activeDirectoryNoticeRef.current = notice;
    setTagDisplayError(undefined);
    setBrowserImageResourceScope(notice);
    if (tagNotice && tagRoot && tagDirectory) {
      setMediaDirectoryNotice((current) => current === notice ? current : "tags\0pending");
      void queueDirectoryNotice(notice, () => setTagDisplayDirectory(tagRoot, tagDirectory)).catch((cause) => {
        if (activeDirectoryNoticeRef.current === notice) setTagDisplayError(String(cause));
      });
    }
  }, [queueDirectoryNotice, tagDirectory, tagNotice, tagRoot, tagsMode]);
  useEffect(activateTagMedia, [activateTagMedia]);
  const openTagFolder = useCallback((folder: { path: string; root: string }) => tagBrowse.show(folder), [tagBrowse.show]);
  const gridScope = tagsMode ? `tags:${tagBrowse.scope}` : `browse:${resultScope}`;
  useLayoutEffect(() => () => { locateRequest.current += 1; }, [gridScope, sidebarMode]);
  const gridPosition = useMemo(() => {
    const saved = gridPositions.current.get(gridScope) ?? { scrollTop: 0 };
    gridPositions.current.delete(gridScope);
    gridPositions.current.set(gridScope, saved);
    if (gridPositions.current.size > 48) {
      const oldest = gridPositions.current.keys().next().value;
      if (oldest !== undefined) gridPositions.current.delete(oldest);
    }
    return saved;
  }, [gridScope]);
  useEffect(() => {
    if (view === "loupe" && activeId) gridPosition.focus = activeId;
  }, [activeId, gridPosition, view]);
  useEffect(() => cancelPendingTagDeletions, []);
  const assets = useMemo(
    () => progressivelyFilterMetadata
      ? filterAndSortAssets(progressivelyEnrichedAssets, query).filter(asset => !deletion.hiddenPaths.has(asset.path))
      : cheapAssets.filter(asset => !deletion.hiddenPaths.has(asset.path)),
    [cheapAssets, progressivelyEnrichedAssets, progressivelyFilterMetadata, query, deletion.hiddenPaths],
  );
  // Defer the list and its position map together. Keep input, selection and
  // deletion changes immediate, and never reuse positions from another query.
  const projection = useMemo(() => ({
    assets, viewport, resultScope, selectedIds, hidden: deletion.hiddenPaths, revision: firstPage?.snapshotRevision,
  }), [assets, viewport, resultScope, selectedIds, deletion.hiddenPaths, firstPage?.snapshotRevision]);
  const deferred = useDeferredValue(projection);
  const display = tupleFilter || deferred.resultScope !== resultScope || deferred.selectedIds !== selectedIds
    || deferred.hidden !== deletion.hiddenPaths || deferred.revision != null && deferred.revision !== projection.revision
    ? projection : deferred;
  const displayedAssets = display.assets;
  const migrationView = useRef({ currentPath, query, progressivelyFilterMetadata, assets });
  migrationView.current = { currentPath, query, progressivelyFilterMetadata, assets };
  const listed = progressivelyFilterMetadata ? assets : cheapAssets;
  const extraPages = reuseMetadataPages ? progressiveMetadataQuery.data?.pages
    : preloadDirectory ? preloadAssetsQuery.data?.pages : undefined;
  // Preserve page identity across appends. Only a filtered listing needs to
  // exclude its visible IDs from the background tail.
  const excludeListed = useMemo(() => {
    if (!extraPages?.length) return;
    const ids = new Set(listed.map(asset => asset.id));
    const filtered = new WeakMap<AssetSummary[], AssetSummary[]>();
    return (page: AssetSummary[]) => {
      const prior = filtered.get(page);
      if (prior) return prior;
      const rest = page.filter(asset => !ids.has(asset.id));
      filtered.set(page, rest);
      return rest;
    };
  }, [listed, Boolean(extraPages?.length)]);
  const remotePages = viewport?.remotePages;
  const preloadPages = useMemo(() => {
    const first = progressivelyFilterMetadata ? [listed]
      : remotePages?.length ? [...sequentialPages, ...remotePages] : sequentialPages;
    return extraPages && excludeListed
      ? [...first, ...extraPages.map(page => excludeListed(page.items))]
      : first;
  }, [progressivelyFilterMetadata, listed, remotePages, sequentialPages, extraPages, excludeListed]);
  const sidecarSnapshotRevision = firstPage?.directoryRevision
    ?? firstPage?.snapshotRevision
    ?? progressiveMetadataQuery.data?.pages[0]?.directoryRevision
    ?? progressiveMetadataQuery.data?.pages[0]?.snapshotRevision
    ?? preloadAssetsQuery.data?.pages[0]?.snapshotRevision;
  useSidecarMetadata(JSON.stringify([activeSession?.id, currentPath, sidecarSnapshotRevision]), preloadPages, !tagsMode && !waitingForBrowseMedia);
  useEffect(() => {
    if (tagsMode || !activeRootPath || !currentPath || sidecarSnapshotRevision == null) return;
    const timer = window.setTimeout(() => {
      void warmTagDirectory(activeRootPath, currentPath, sidecarSnapshotRevision).catch(() => undefined);
    }, 250);
    return () => { window.clearTimeout(timer); void stopWarmingTags().catch(() => undefined); };
  }, [activeRootPath, currentPath, sidecarSnapshotRevision, tagsMode]);
  const total = progressivelyFilterMetadata
    ? assets.length
    : Math.max(0, (resultData?.pages[0]?.total ?? 0) - cheapAssets.filter(asset => deletion.hiddenPaths.has(asset.path)).length);
  const heldReviewAsset = globalPeople.enabled && globalPeople.heldAsset?.id === activeId ? globalPeople.heldAsset : undefined;
  const retainingReview = view === "loupe" && !!heldReviewAsset;
  const activeAsset = assets.find((asset) => asset.id === activeId) ?? heldReviewAsset;
  const selectedAssets = useMemo(() => {
    const ids = new Set(selectedIds);
    return (tagsMode ? tagBrowse.assets : assets).filter(asset => ids.has(asset.id));
  }, [assets, selectedIds, tagBrowse.assets, tagsMode]);
  const selectedPaths = useMemo(() => selectedAssets.map(asset => asset.path), [selectedAssets]);
  const inspectorAsset = tagsMode ? (tagMediaReady ? tagBrowse.active ?? tagBrowse.held?.asset : undefined) : waitingForBrowseMedia ? undefined : activeAsset;
  const selectionPath = inspectorAsset?.path;
  useLayoutEffect(() => {
    void setMediaSelection(selectionPath).catch(console.warn);
  }, [selectionPath]);
  useLayoutEffect(() => () => {
    void setMediaSelection().catch(console.warn);
  }, []);
  // The status bar reports the selected photo's position in the visible order,
  // not how many thumbs happen to be paged in so far.
  const activeOrdinal = useMemo(() => {
    if (!display.viewport) return activeAssetOrdinal(displayedAssets, activeId);
    const index = display.viewport.indexOf(activeId);
    return index === undefined ? undefined : index + 1;
  }, [activeId, displayedAssets, display.viewport]);
  const visibleActive = activeOrdinal === undefined ? undefined :
    display.viewport ? display.viewport.at(activeOrdinal - 1) : displayedAssets[activeOrdinal - 1];
  const statusAsset = view === "loupe" ? visibleActive ?? heldReviewAsset ?? displayedAssets[0] : visibleActive;
  const statusPath = statusAsset?.path ?? currentPath ?? t("noFolderOpen");
  const statusName = statusAsset && statusPath.endsWith(statusAsset.name) ? statusAsset.name : "";
  const statusDirectory = statusPath.slice(0, statusPath.length - statusName.length);
  const progressiveWorkPending = progressivelyFilterMetadata && (
    progressiveMetadataQuery.isFetching ||
    !progressiveMetadataQuery.isError && (progressiveMetadataQuery.hasNextPage || metadataProjectionPending)
  );
  const assetsLoading = progressivelyFilterMetadata
    ? assets.length === 0 && progressiveWorkPending
    : assetsQuery.isLoading;
  const assetsError = progressivelyFilterMetadata
    ? progressiveMetadataQuery.error
    : assetsQuery.error ?? viewport?.error;
  const resultsLoaded = progressivelyFilterMetadata ? !!progressiveMetadataQuery.data : !!resultData;
  const locatedPhoto = sidebarMode === "browse" && browsePhotoLocation?.sessionId === activeSession?.id &&
    browsePhotoLocation?.directory === currentPath && browsePhotoLocation?.photo.id === activeId
    ? browsePhotoLocation?.photo : undefined;
  useEffect(() => {
    if (!browsePhotoLocation) return;
    if (!locatedPhoto) {
      setBrowsePhotoLocation(undefined);
      return;
    }
    if (resultData && !assetsQuery.isFetching && !assetsQuery.hasNextPage && !assetsError &&
        !assets.some((asset) => asset.id === locatedPhoto.id)) {
      setBrowsePhotoLocation(undefined);
      clearSelection();
      setError(t("locatePhotoMissing").replace("{name}", locatedPhoto.name));
    }
  }, [assets, assetsError, assetsQuery.hasNextPage, assetsQuery.isFetching, browsePhotoLocation,
    clearSelection, locatedPhoto, resultData, t]);
  useEffect(() => {
    if (!migrationFocus) return;
    const more = progressivelyFilterMetadata ? progressiveMetadataQuery.hasNextPage : assetsQuery.hasNextPage;
    if (activeId !== migrationFocus || displayedAssets.some(asset => asset.id === migrationFocus)
      || (resultsLoaded && !more && !assetsLoading && !assetsQuery.isFetching && !progressiveWorkPending)) {
      setMigrationFocus(undefined);
    }
  }, [activeId, assetsLoading, assetsQuery.hasNextPage, assetsQuery.isFetching, displayedAssets, migrationFocus,
    progressiveMetadataQuery.hasNextPage, progressiveWorkPending, progressivelyFilterMetadata, resultsLoaded]);
  const retryAssets = () => {
    if (viewport?.error && !assetsQuery.error) {
      viewport.retry();
      return;
    }
    if (progressiveMetadataQuery.isFetchNextPageError && progressivelyFilterMetadata) {
      void progressiveMetadataQuery.fetchNextPage({ cancelRefetch: false });
    } else {
      void (progressivelyFilterMetadata ? progressiveMetadataQuery : assetsQuery).refetch();
    }
  };
  const fetchNextAssetsPage = useCallback(() => {
    if (progressivelyFilterMetadata) return;
    // Scroll events can race the query's fetching-state render. Repeated calls
    // must leave the active page request running instead of restarting it.
    void assetsQuery.fetchNextPage({ cancelRefetch: false });
  }, [assetsQuery.fetchNextPage, progressivelyFilterMetadata]);
  useBackgroundAssetPagination({
    scopeKey: JSON.stringify([activeSession?.id, currentPath, query]),
    enabled: Boolean(!tagsMode && activeSession && currentPath && !progressivelyFilterMetadata && !viewport?.busy),
    pageCount: assetsQuery.data?.pages.length ?? 0,
    hasNextPage: assetsQuery.hasNextPage,
    isFetching: assetsQuery.isFetching,
    isError: assetsQuery.isError,
    fetchNextPage: assetsQuery.fetchNextPage,
  });
  const filteredFocusAction = focusRestoreAction(
    assets,
    filteredFocusRestoreId,
    Boolean(assetsQuery.hasNextPage),
    assetsQuery.isFetchingNextPage,
  );
  useEffect(() => {
    if (tagsMode || !filteredFocusRestoreId) return;
    if (activeId !== filteredFocusRestoreId || filteredFocusAction === "none") {
      filteredFocusRef.current = undefined;
      return;
    }
    if (filteredFocusAction === "fetch") {
      fetchNextAssetsPage();
    } else if (filteredFocusAction === "fallback" && assets[0]) {
      filteredFocusRef.current = undefined;
      select(assets[0].id);
    }
  }, [activeId, assets, fetchNextAssetsPage, filteredFocusAction, filteredFocusRestoreId, select, tagsMode]);
  const currentBrowseProgress = browseProgress?.sessionId === activeSession?.id && browseProgress?.directory === currentPath
    ? browseProgress : (progressivelyFilterMetadata ? progressiveMetadataQuery : assetsQuery).data?.pages[0]?.progress;
  const readingFilterMetadata = progressivelyFilterMetadata && (
    !!progressiveMetadataQuery.data ||
    currentBrowseProgress?.stage === "ready" ||
    currentBrowseProgress?.stage === "stale"
  );
  const importSummary = folderImportSummary(folderImport);
  const importNotice: StatusNotice | undefined = folderImportNotice(folderImport, t);
  useEffect(() => {
    if (!activeRootPath || (!assetsError && currentBrowseProgress?.stage !== "stale" && !error)) return;
    let cancelled = false;
    void checkLibraryRoot(activeRootPath).catch(cause => {
      if (cancelled) return;
      setFolderRestoreStates(current => current.some(item => item.rootPath === activeRootPath && item.status === "failed") ? current :
        [...current.filter(item => item.rootPath !== activeRootPath), { rootPath: activeRootPath, status: "failed", error: String(cause) }]);
    });
    return () => { cancelled = true; };
  }, [activeRootPath, assetsError, currentBrowseProgress?.stage, error]);

  const notice: StatusNotice | undefined = error || foldersQuery.isError
    ? { kind: "error", message: error ?? String(foldersQuery.error), detail: undefined }
    : recoveryNotice ? { kind: "status", message: recoveryNotice, detail: undefined }
    : importNotice ?? (currentBrowseProgress?.stage === "stale"
      ? { kind: "status", message: t("browseSnapshotOffline"), detail: currentBrowseProgress.error ?? undefined }
      : currentBrowseProgress?.source === "snapshot"
        ? { kind: "status", message: t("browseSnapshotChecking"), detail: undefined }
        : undefined);
  // A clean result is transient; failures stay until dismissed so the reason is readable.
  const importSettledCleanly = folderImport.visible && !importSummary.pending
    && importSummary.failed === 0 && !folderImport.error;
  useEffect(() => {
    if (!importSettledCleanly) return;
    const timer = window.setTimeout(() => setFolderImport(dismissFolderImport()), IMPORT_NOTICE_MS);
    return () => window.clearTimeout(timer);
  }, [importSettledCleanly]);
  useEffect(() => {
    setNoticeExpanded(false);
  }, [notice?.message]);
  useEffect(() => {
    if (tagsMode || assetsLoading || !activeSession || !currentPath) return;
    const requested = performance.now();
    const frame = requestAnimationFrame(() => {
      recordBrowseTiming("first-page-render-frame", { directory: currentPath, afterCommitMs: performance.now() - requested, total });
    });
    return () => cancelAnimationFrame(frame);
  }, [activeSession?.id, currentPath, assetsLoading, tagsMode]);

  useBackgroundAssetPagination({
    scopeKey: JSON.stringify([activeSession?.id, currentPath]),
    enabled: preloadDirectory,
    pageCount: preloadAssetsQuery.data?.pages.length ?? 0,
    hasNextPage: preloadAssetsQuery.hasNextPage,
    isFetching: preloadAssetsQuery.isFetching,
    isError: preloadAssetsQuery.isError,
    fetchNextPage: preloadAssetsQuery.fetchNextPage,
  });

  useEffect(() => {
    if (
      !tagsMode && progressivelyFilterMetadata &&
      progressiveMetadataQuery.hasNextPage &&
      !progressiveMetadataQuery.isFetching &&
      !progressiveMetadataQuery.isError
    ) {
      void progressiveMetadataQuery.fetchNextPage({ cancelRefetch: false });
    }
  }, [
    progressiveMetadataQuery.data?.pages.length,
    progressiveMetadataQuery.fetchNextPage,
    progressiveMetadataQuery.hasNextPage,
    progressiveMetadataQuery.isFetching,
    progressiveMetadataQuery.isError,
    progressivelyFilterMetadata,
    tagsMode,
  ]);

  useEffect(() => {
    if (!perfScenario && onboarding !== "new") saveFolderOnboarding(onboarding);
  }, [onboarding, perfScenario]);

  const continueAfterImport = useCallback(() => {
    setOnboarding((current) => current === "new" || current === "reset" ? "grid" : current);
  }, []);

  const resetOnboarding = () => {
    setOnboarding("reset");
    useWorkspaceStore.setState({ leftPanelOpen: true });
    setSidebarMode("browse");
    toggleSettings();
  };

  /**
   * Open one root and register it in the library. Registration is what schedules
   * the background index and it is idempotent, so re-adding an existing root is
   * safe. This variant throws so a multi-folder import can report per-root
   * failures instead of collapsing them into one error banner.
   */
  const registerRoot = useCallback(async (path: string, activate: boolean, onOpened?: (root: string) => void) => {
    const opened = await openFolder(path);
    // Registration can publish an index outcome before its IPC response arrives.
    onOpened?.(opened.rootPath);
    if (!perfScenario) await addLibraryRoot(opened.rootPath);
    queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) => {
      const existing = current.find((item) => item.rootPath === opened.rootPath);
      return existing ? current : [...current, opened];
    });
    setWorkspace((current) => ({
      ...current,
      activeRoot: activate ? opened.rootPath : current.activeRoot,
      currentDirectories: {
        ...current.currentDirectories,
        [opened.rootPath]: current.currentDirectories[opened.rootPath] ?? opened.rootPath,
      },
    }));
    return opened;
  }, [perfScenario, queryClient]);

  /**
   * Raw open, without the import affordance. Only the perf harness uses this:
   * its scenario folders must not be registered or narrated.
   */
  const openPath = useCallback(async (path: string) => {
    setError(undefined);
    try {
      clearSelection();
      await registerRoot(path, true);
    } catch (cause) {
      setError(String(cause));
    }
  }, [clearSelection, registerRoot]);

  /**
   * The one import pipeline, shared by the drop target and the folder picker:
   * open and register each folder in the given order — exactly what opening a
   * folder already did, plus progress narration. No resolution pass and no
   * analysis of how the paths relate to each other or to the library.
   */
  const startFolderImport = useCallback(async (paths: string[]) => {
    if (!paths.length) return;
    setError(undefined);
    setFolderImport(beginFolderImport(paths));
    clearSelection();
    let firstRoot: string | undefined;
    for (const [index, path] of paths.entries()) {
      try {
        const opened = await registerRoot(path, firstRoot === undefined, root =>
          setFolderImport(state => attachImportRoot(state, index, root)));
        if (!firstRoot) continueAfterImport();
        firstRoot ??= opened.rootPath;
        setFolderImport((state) => applyEntryOpened(state, opened.rootPath));
        // The browser demo has no background indexer or event stream, so an
        // imported folder is settled here instead of leaving the row spinning.
        if (!isTauri()) {
          setFolderImport((state) =>
            applyIndexCompleted(state, { rootPath: opened.rootPath, assetCount: 0, directoryCount: 0 }));
        }
      } catch (cause) {
        setFolderImport((state) => applyEntryFailure(state, path, String(cause)));
      }
    }
  }, [clearSelection, continueAfterImport, registerRoot]);

  /** The "+" button uses the picker, then the same pipeline as a drop. */
  const handleOpen = useCallback(async () => {
    const path = await chooseFolder();
    if (path) await startFolderImport([path]);
  }, [startFolderImport]);

  const retryFolderImport = useCallback(async (path: string) => {
    try {
      const opened = await registerRoot(path, false, root =>
        setFolderImport(state => applyEntryRetried(state, root)));
      if (!isTauri()) {
        setFolderImport(state => applyIndexCompleted(state, { rootPath: opened.rootPath, assetCount: 0, directoryCount: 0 }));
      }
      continueAfterImport();
    } catch (cause) {
      setFolderImport((state) => applyEntryFailure(state, path, String(cause)));
    }
  }, [continueAfterImport, registerRoot]);

  const retryFailedImports = useCallback(async () => {
    for (const entry of failedImportEntries(folderImport)) {
      await retryFolderImport(entry.rootPath ?? entry.droppedPath);
    }
  }, [folderImport, retryFolderImport]);

  const dropState = useFolderDrop(startFolderImport);

  /** Dismissing a status-bar message also retires a finished import result. */
  const dismissStatusNotice = useCallback(() => {
    setError(undefined);
    setNoticeExpanded(false);
    setRecoveryNotice(undefined);
    setFolderImport(dismissFolderImport());
  }, []);

  const handleNavigate = useCallback((session: FolderSession, path: string) => {
    notifyActiveDirectory(session, path);
    clearSelection();
    setWorkspace((current) => ({
      ...current,
      activeRoot: session.rootPath,
      currentDirectories: { ...current.currentDirectories, [session.rootPath]: path },
    }));
  }, [clearSelection, notifyActiveDirectory]);

  const locateResult = async (target: AssetSummary | TagBrowseFolder) => {
    const photo = "id" in target ? target : undefined;
    const directory = photo ? parentFolderPath(photo.path) : target.path;
    // Scoped results belong to their original session, even for nested roots.
    const rootPath = tagsMode
      ? tagBrowse.tree?.roots.filter((root) => isSameOrDescendantPath(root, directory))
        .sort((left, right) => right.length - left.length)[0]
      : activeRootPath;
    const request = ++locateRequest.current;
    const selection = useWorkspaceStore.getState().selectedIds;
    const isCurrent = () => {
      const state = useWorkspaceStore.getState();
      return request === locateRequest.current && state.sidebarMode === sidebarMode && selection === state.selectedIds;
    };
    try {
      if (!rootPath || !isSameOrDescendantPath(rootPath, directory)) throw new Error(t("folderUnavailable"));
      await checkLibraryRoot(directory);
      if (!isCurrent()) return;
      let session = queryClient.getQueryData<FolderSession[]>(["open-folders"])
        ?.find((candidate) => candidate.rootPath === rootPath);
      if (!tagsMode && (!session || session.id !== activeSession?.id)) return;
      if (!session) {
        const roots = await listLibraryRoots();
        if (!isCurrent()) return;
        if (!roots.includes(rootPath)) throw new Error(t("folderUnavailable"));
        const opened = await openFolder(rootPath);
        const currentRoots = await listLibraryRoots();
        if (!isCurrent()) return;
        if (opened.rootPath !== rootPath || !currentRoots.includes(rootPath)) throw new Error(t("folderUnavailable"));
        const restored = queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
          insertRestoredFolder(current, opened, currentRoots));
        session = restored?.find((candidate) => candidate.rootPath === rootPath) ?? opened;
        setFolderRestoreStates((current) => current.filter((state) => state.rootPath !== rootPath));
      }
      setSidebarMode("browse");
      handleNavigate(session, directory);
      clearSearch();
      if (photo) {
        filteredFocusRef.current = undefined;
        useWorkspaceStore.setState({ tagPresence: "all", minimumRating: undefined, colorLabels: [], pickLabels: [] });
        select(photo.id);
        setBrowsePhotoLocation({ sessionId: session.id, directory, photo });
      }
      useWorkspaceStore.setState({ view: "grid", leftPanelOpen: true });
      setFolderReveal({ sessionId: session.id, path: directory });
      setError(undefined);
    } catch (cause) {
      if (isCurrent()) setError(String(cause));
    }
  };

  const openPersonFolder = useCallback(async (path: string) => {
    const destination = await resolvePersonFolder(path, sessions, checkLibraryRoot,
      folder => registerRoot(folder, false));
    handleNavigate(destination.session, destination.path);
    clearSearch();
    useWorkspaceStore.setState({ view: "grid", leftPanelOpen: true });
    setSidebarMode("people");
    globalPeople.setSurface("folder");
    setError(undefined);
    setFolderReveal({ sessionId: destination.session.id, path: destination.path });
    continueAfterImport();
  }, [sessions, registerRoot, handleNavigate, clearSearch, continueAfterImport, globalPeople.setSurface]);

  const setRootFailure = useCallback((path: string, cause: unknown) => {
    setFolderRestoreStates(current => replaceFolderRestoreFailure(current, path, String(cause)));
  }, []);

  const recoverSession = useCallback(async (oldPath: string, path: string) => {
    await checkLibraryRoot(path);
    const session = await openFolder(path);
    setError(undefined);
    retiredRoots.current.add(path);
    const roots = await listLibraryRoots();
    clearSelection();
    queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
      insertRestoredFolder(current.filter(item => item.rootPath !== oldPath && item.rootPath !== path), session, roots));
    setFolderRestoreStates(current => current.filter(item => item.rootPath !== oldPath && item.rootPath !== path));
    setWorkspace(current => {
      const currentDirectories = { ...current.currentDirectories };
      delete currentDirectories[oldPath];
      currentDirectories[path] = path;
      return { ...current, activeRoot: path, currentDirectories };
    });
    await queryClient.invalidateQueries({ queryKey: ["folder-people"] });
  }, [clearSelection, queryClient]);

  const handleRetryRoot = useCallback(async (path: string) => {
    try { await recoverSession(path, path); }
    catch (cause) { setRootFailure(path, cause); throw cause; }
  }, [recoverSession, setRootFailure]);

  const handleRemoveRoot = useCallback(async (path: string) => {
    const roots = await removeLibraryRoot(path);
    setError(undefined);
    retiredRoots.current.add(path);
    setFolderRestoreStates(current => current.filter(item => item.rootPath !== path));
    queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) => current.filter(item => roots.includes(item.rootPath)));
    setWorkspace(current => {
      const currentDirectories = { ...current.currentDirectories }; delete currentDirectories[path];
      return { ...current, currentDirectories, activeRoot: current.activeRoot === path ? roots[0] : current.activeRoot };
    });
    forgetThumbnailOrientation(path);
    clearSelection();
  }, [clearSelection, forgetThumbnailOrientation, queryClient]);

  const handleRelocateRoot = useCallback(async (plan: RootRelocationPlan) => {
    const result = await relocateLibraryRoot(plan);
    retiredRoots.current.add(plan.oldRoot);
    setFolderRestoreStates(current => current.filter(item => item.rootPath !== plan.oldRoot));
    queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) => current.filter(item => item.rootPath !== plan.oldRoot));
    forgetThumbnailOrientation(plan.oldRoot);
    const message = t("folderRecoverySummary").replace("{linked}", String(result.linkedFiles))
      .replace("{review}", String(result.needsReview)).replace("{missing}", String(result.missingFiles))
      .replace("{cached}", String(result.reusedArtifacts)).replace("{failed}", String(result.cacheFailures));
    setRecoveryNotice(message);
    try { await recoverSession(plan.oldRoot, result.rootPath); }
    catch (cause) { setRootFailure(result.rootPath, cause); }
  }, [forgetThumbnailOrientation, queryClient, recoverSession, setRootFailure, t]);

  const chooseMigrationDestination = useCallback(async (session: FolderSession, entry: DirectorySummary) => {
    try {
      const destinationParent = await chooseFolder();
      if (destinationParent) setMigrationRequest({ sessionId: session.id, source: entry.path, destinationParent, name: entry.name });
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  const confirmMigration = async () => {
    if (!migrationRequest || migrationBusy) return;
    setMigrationRequest(undefined);
    setStartingMigration(true);
    setError(undefined);
    try {
      const request = migrationRequest;
      const record = await startFolderMigration(request.sessionId, request.source, request.destinationParent);
      queryClient.setQueryData<Migration[]>(["folder-migrations"], (current = []) =>
        [record, ...current.filter(item => item.id !== record.id)]);
      void queryClient.invalidateQueries({ queryKey: ["folder-migrations"] });
    } catch (cause) {
      setError(String(cause));
    } finally {
      setStartingMigration(false);
    }
  };

  const confirmMigrationRestore = async () => {
    if (!restoreMigration || migrationBusy) return;
    const id = restoreMigration.id;
    setRestoreMigration(undefined);
    setStartingMigration(true);
    setError(undefined);
    try {
      const record = await restoreFolderMigrationSource(id);
      retiredRoots.current.delete(record.source);
      setFolderRestoreStates(current => current.filter(item => item.rootPath !== record.source));
      await Promise.all(["folder-migrations", "open-folders", "assets", "directory-tree"].map(key =>
        queryClient.invalidateQueries({ queryKey: [key] })));
    } catch (cause) {
      setError(String(cause));
    } finally {
      setStartingMigration(false);
    }
  };

  useEffect(() => {
    const move = migrationRecords?.slice().reverse().find(record =>
      record.switched && Number(record.id) > (workspace.lastFolderMigration ?? 0));
    if (!move || applyingMigration.current) return;
    applyingMigration.current = move.id;
    const switchFolder = async () => {
      const cached = queryClient.getQueryData<FolderSession[]>(["open-folders"]) ?? [];
      const sourceSession = cached.find(session => session.rootPath === move.source);
      if (sourceSession) retiredRoots.current.add(move.source);
      try {
        const destination = cached.find(session => session.rootPath === move.destination) ?? await openFolder(move.destination);
        const current = migrationView.current;
        const followsActive = Boolean(current.currentPath && isSameOrDescendantPath(move.source, current.currentPath));
        const oldPath = followsActive ? current.currentPath : undefined;
        if (oldPath && !current.progressivelyFilterMetadata) {
          const path = remapMigratedPath(move, oldPath);
          const queryKey = ["assets", destination.id, path, current.query];
          if (!queryClient.getQueryData(queryKey)) {
            try {
              const active = current.assets.find(asset => asset.id === useWorkspaceStore.getState().activeId);
              const [mappedActive] = active ? await mapFolderMigrationSelection(move.id, [active.path]) : [];
              const pages: Page<AssetSummary>[] = [];
              const pageParams: (typeof firstBrowseCursor)[] = [];
              let cursor: typeof firstBrowseCursor | undefined = firstBrowseCursor;
              // The source view stays mounted while the destination loads the
              // pages needed to keep the active photo in view.
              const pageLimit = Math.ceil(current.assets.length / 250) + 1;
              while (cursor && pages.length < pageLimit && migrationView.current.currentPath === oldPath) {
                const page = await listAssets(destination.id, path, current.query, cursor.offset, cursor.snapshotRevision);
                pageParams.push(cursor);
                pages.push(page);
                if (!mappedActive || page.items.some(asset => asset.id === mappedActive)) break;
                cursor = nextBrowseCursor(page);
              }
              if (pages.length) queryClient.setQueryData<InfiniteData<Page<AssetSummary>>>(queryKey, { pages, pageParams });
            } catch {
              // The destination stays selected if the regular browse query needs to retry.
            }
          }
        }
        const latest = migrationView.current;
        if (latest.currentPath && isSameOrDescendantPath(move.source, latest.currentPath)) {
          const selection = useWorkspaceStore.getState();
          const paths = new Map(latest.assets.map(asset => [asset.id, asset.path]));
          const ids = [...new Set([...selection.selectedIds, ...(selection.activeId ? [selection.activeId] : [])])]
            .filter(id => paths.has(id));
          const mapped = ids.length
            ? await mapFolderMigrationSelection(move.id, ids.map(id => paths.get(id)!)).catch(cause => {
              setError(String(cause));
              return [];
            })
            : [];
          if (migrationView.current.currentPath === latest.currentPath) {
            const migratedIds = new Map(ids.map((id, index) => [id, mapped[index]]));
            const state = useWorkspaceStore.getState();
            const nextActive = state.activeId ? migratedIds.get(state.activeId) ?? undefined : undefined;
            useWorkspaceStore.setState({
              activeId: nextActive,
              selectedIds: state.selectedIds.flatMap(id => migratedIds.get(id) ?? []),
            });
            filteredFocusRef.current = nextActive;
            setMigrationFocus(nextActive);
            setFolderReveal({ sessionId: destination.id, path: remapMigratedPath(move, latest.currentPath) });
          }
        }
        queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) => {
          if (current.some(session => session.rootPath === move.destination)) return current.filter(session => session.rootPath !== move.source);
          if (current.some(session => session.rootPath === move.source)) {
            return current.map(session => session.rootPath === move.source ? destination : session);
          }
          return [...current, destination];
        });
        setFolderRestoreStates(current => current.filter(item => item.rootPath !== move.source && item.rootPath !== move.destination));
        for (const session of cached.filter(session => session.rootPath !== move.source)) {
          const changed = [...new Set([move.source, move.destination]
            .filter(path => isSameOrDescendantPath(session.rootPath, path))
            .map(parentFolderPath))];
          if (!changed.length) continue;
          void (async () => {
            for (const directory of changed) {
              const tree = await refreshDirectory(session.id, directory);
              queryClient.setQueryData<DirectoryTreeSnapshot>(["directory-tree", session.id], current => acceptDirectoryTreeSnapshot(current, tree));
            }
            await queryClient.invalidateQueries({ queryKey: ["directory-search", session.id] });
          })().catch(() => undefined);
        }
        void queryClient.invalidateQueries({ queryKey: ["folder-people"] });
      } catch (cause) {
        setRootFailure(move.destination, cause);
        queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
          current.filter(item => item.rootPath !== move.source));
      } finally {
        setTupleSelections(current => Object.fromEntries(
          Object.entries(current).map(([path, selection]) => [remapMigratedPath(move, path), selection]),
        ));
        setWorkspace(current => ({
          ...remapMigratedWorkspace(current, move),
          lastFolderMigration: Number(move.id),
        }));
        applyingMigration.current = undefined;
      }
    };
    void switchFolder();
  }, [migrationRecords, queryClient, setRootFailure, workspace.lastFolderMigration]);

  const handleRemove = useCallback(async (session: FolderSession) => {
    setError(undefined);
    try {
      const roots = await removeLibraryRoot(session.rootPath);
      retiredRoots.current.add(session.rootPath);
      setFolderRestoreStates(current => current.filter(item => item.rootPath !== session.rootPath));
      clearSelection();
      queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
        current.filter((item) => roots.includes(item.rootPath)),
      );
      setWorkspace((current) => {
        const currentDirectories = { ...current.currentDirectories };
        delete currentDirectories[session.rootPath];
        const activeRoot = current.activeRoot === session.rootPath
          ? roots[0]
          : current.activeRoot;
        return { ...current, activeRoot, currentDirectories };
      });
      forgetThumbnailOrientation(session.rootPath);
    } catch (cause) {
      setError(String(cause));
    }
  }, [clearSelection, forgetThumbnailOrientation, queryClient]);

  const handleFolderSortChange = useCallback((nextSort: FolderSort) => {
    setWorkspace((current) => ({
      ...current,
      folderSort: nextSort,
      folderDragEnabled: nextSort === "import" ? current.folderDragEnabled : false,
    }));
  }, []);

  const handleFolderDragEnabledChange = useCallback((enabled: boolean) => {
    setWorkspace((current) => ({
      ...current,
      folderDragEnabled: enabled,
      folderSort: enabled ? "import" : current.folderSort,
    }));
  }, []);

  const handleReorderFolders = useCallback(async (rootPaths: string[]) => {
    setError(undefined);
    const previous = queryClient.getQueryData<FolderSession[]>(["open-folders"]);
    const byPath = new Map(previous?.map((session) => [session.rootPath, session]));
    queryClient.setQueryData<FolderSession[]>(
      ["open-folders"],
      rootPaths.flatMap((path) => {
        const session = byPath.get(path);
        return session ? [session] : [];
      }),
    );
    try {
      const allRoots = await listLibraryRoots();
      await reorderLibraryRoots(mergeVisibleFolderOrder(allRoots, rootPaths));
    } catch (cause) {
      queryClient.setQueryData(["open-folders"], previous);
      setError(String(cause));
    }
  }, [queryClient]);

  const refreshSession = useCallback(async (session: FolderSession, directory = session.rootPath) => {
    await Promise.all([
      queryClient.cancelQueries({ queryKey: ["assets", session.id, directory] }),
      queryClient.cancelQueries({ queryKey: ["preload-assets", session.id, directory] }),
      queryClient.cancelQueries({ queryKey: ["progressive-metadata-assets", session.id, directory] }),
      queryClient.cancelQueries({ queryKey: ["directory-tree", session.id] }),
    ]);
    const tree = await refreshDirectory(session.id, directory);
    queryClient.setQueryData<DirectoryTreeSnapshot>(
      ["directory-tree", session.id],
      (current) => acceptDirectoryTreeSnapshot(current, tree),
    );
    invalidateMetadataDirectory(directory);
    invalidateImageDirectory(directory);
    queryClient.removeQueries({ queryKey: ["asset-render"] });
    await Promise.all([
      queryClient.invalidateQueries({ queryKey: ["assets", session.id, directory] }),
      queryClient.invalidateQueries({ queryKey: ["preload-assets", session.id, directory] }),
      queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets", session.id, directory] }),
      queryClient.invalidateQueries({ queryKey: ["directory-search", session.id] }),
    ]);
  }, [queryClient]);

  const handleRefresh = useCallback(async () => {
    if (isRefreshing || restoringFolders) return;
    setError(undefined);
    setIsRefreshing(true);
    try {
      const roots = await listLibraryRoots();
      for (const root of roots) retiredRoots.current.delete(root);
      const available = new Set<string>();
      await restoreFoldersProgressively(roots, workspace.activeRoot, async path => {
        const previous = sessions.find(session => session.rootPath === path);
        const failed = folderRestoreStates.some(state => state.rootPath === path && state.status === "failed");
        return previous && !failed ? previous : openFolder(path);
      }, session => {
        if (retiredRoots.current.has(session.rootPath)) return;
        available.add(session.rootPath);
        queryClient.setQueryData<FolderSession[]>(["open-folders"], (current = []) =>
          insertRestoredFolder(current.filter(item => item.rootPath !== session.rootPath), session, roots));
      }, states => setFolderRestoreStates(current => mergeFolderRestoreStates(current,
        states.filter(state => !retiredRoots.current.has(state.rootPath)))), checkLibraryRoot);
      if (!activeSession || !currentPath || !available.has(activeSession.rootPath)) return;
      const refreshedSession = queryClient.getQueryData<FolderSession[]>(["open-folders"])
        ?.find(session => session.rootPath === activeSession.rootPath);
      if (!refreshedSession) return;
      await refreshSession(refreshedSession, currentPath);
    } catch (cause) {
      setError(String(cause));
    } finally {
      setIsRefreshing(false);
    }
  }, [activeSession, currentPath, isRefreshing, restoringFolders, sessions, folderRestoreStates, workspace.activeRoot, queryClient, refreshSession]);

  const handleTrashAssets = useCallback(async (targets: AssetSummary[], context?: { session?: FolderSession; directory?: string }) => {
    if (!targets.length) return;
    const { session, directory } = context ?? { session: activeSession, directory: currentPath };
    setError(undefined);
    try {
      await Promise.all([
        queryClient.cancelQueries({ queryKey: ["assets", session?.id, directory] }),
        queryClient.cancelQueries({ queryKey: ["preload-assets", session?.id, directory] }),
        queryClient.cancelQueries({ queryKey: ["progressive-metadata-assets", session?.id, directory] }),
      ]);
      const paths = targets.map((asset) => asset.path);
      await deletePaths(paths, session?.deletionMode ?? "trash");
      for (const asset of targets) queryClient.removeQueries({ queryKey: ["asset-render", asset.id] });
      for (const key of ["assets", "preload-assets", "progressive-metadata-assets"] as const) {
        queryClient.setQueriesData<InfiniteData<Page<AssetSummary>, unknown>>(
          { queryKey: [key, session?.id, directory] },
          (data) => paths.reduce(
            (current, path) => removeAssetFromInfiniteData(current, path),
            data,
          ),
        );
      }
      for (const path of paths) {
        invalidateMetadataAsset(path);
        invalidateImageAsset(path);
      }

      if (session && directory) {
        const tree = await refreshDirectory(session.id, directory);
        queryClient.setQueryData<DirectoryTreeSnapshot>(
          ["directory-tree", session.id],
          (current) => acceptDirectoryTreeSnapshot(current, tree),
        );
        if (tagsMode) {
          // This explicit file action invalidates the directory snapshot. A
          // verified listing allows its remaining tagged photos back into the view.
          await listAssets(session.id, directory, preloadQuery, 0);
        }
        await Promise.all([
          queryClient.invalidateQueries({ queryKey: ["assets", session.id, directory] }),
          queryClient.invalidateQueries({ queryKey: ["preload-assets", session.id, directory] }),
          queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets", session.id, directory] }),
          queryClient.invalidateQueries({ queryKey: ["directory-search", session.id] }),
        ]);
      }
    } catch (cause) {
      setError(String(cause));
    }
  }, [activeSession, currentPath, preloadQuery, queryClient, tagsMode]);

  const handleTrashFolder = useCallback(async (session: FolderSession, path: string) => {
    setError(undefined);
    try {
      await deletePaths([path], session.deletionMode);
      if (path === session.rootPath) {
        await handleRemove(session);
        return;
      }

      const parent = parentFolderPath(path);
      clearSelection();
      if (activeSession?.rootPath === session.rootPath && currentPath && isSameOrDescendantPath(path, currentPath)) {
        setWorkspace((current) => ({
          ...current,
          currentDirectories: { ...current.currentDirectories, [session.rootPath]: parent },
        }));
      }
      await queryClient.cancelQueries({ queryKey: ["directory-tree", session.id] });
      const tree = await refreshDirectory(session.id, parent);
      queryClient.setQueryData<DirectoryTreeSnapshot>(
        ["directory-tree", session.id],
        (current) => acceptDirectoryTreeSnapshot(current, tree),
      );
      await Promise.all([
        queryClient.invalidateQueries({ queryKey: ["assets", session.id] }),
        queryClient.invalidateQueries({ queryKey: ["preload-assets", session.id] }),
        queryClient.invalidateQueries({ queryKey: ["progressive-metadata-assets", session.id] }),
        queryClient.invalidateQueries({ queryKey: ["directory-search", session.id] }),
      ]);
    } catch (cause) {
      setError(String(cause));
    }
  }, [activeSession?.rootPath, clearSelection, currentPath, handleRemove, queryClient]);

  const handleCopyPath = useCallback(async (
    rootPath: string,
    path: string,
    relative: boolean,
  ) => {
    setError(undefined);
    try {
      await copyText(relative ? relativeFolderPath(rootPath, path) : path);
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  const handleOpenExternal = useCallback(async (path: string, appId?: string) => {
    setError(undefined);
    try {
      if (!isTauri()) throw new Error(t("externalDesktopOnly"));
      if (appId) await openAssetWithApplication(path, appId);
      else await openAssetWithSystemDialog(path);
    } catch (cause) { setError(String(cause)); }
  }, [t]);

  const handleOpenInFileManager = useCallback(async (path: string) => {
    setError(undefined);
    try {
      await openInFileManager(path);
    } catch (cause) {
      setError(String(cause));
    }
  }, []);

  const emptySearch = !retainingReview && !displayedAssets.length;
  const searchFeedback = assetsError
    ? resultsLoaded && (!progressivelyFilterMetadata || assets.length > 0) &&
      <SearchFeedback empty={emptySearch} message={String(assetsError)} onRetry={retryAssets} t={t} />
    : partialSearch && activeSession && <SearchFeedback empty={emptySearch}
        message={searchStatus === "failed"
          ? [t("searchIncomplete"), searchRetry.error && String(searchRetry.error)].filter(Boolean).join(" · ")
          : t(emptySearch ? "searchIndexing" : "searchPartial")}
        onRetry={searchStatus === "failed" ? () => searchRetry.mutate(activeSession) : undefined}
        retrying={searchRetry.isPending || isRefreshing} t={t} />;
  const peopleLibraryOpen = peopleMode && globalPeople.surface === "library";
  useEmptyWorkspaceCommands(videoId == null && !peopleLibraryOpen &&
    (tagsMode ? !tagBrowse.total && !tagBrowse.held : !activeSession || emptySearch));
  const emptyLibrary = sessions.length === 0 && folderRestoreStates.length === 0;
  let guideStep: GuideStep | undefined;
  if (!perfScenario && !restoringFolders && !settingsOpen && sidebarMode === "browse" && onboarding !== "done") {
    if (onboarding === "reset" || (onboarding === "new" && emptyLibrary) || (onboarding !== "new" && !activeSession)) {
      guideStep = "folder";
    } else if (onboarding !== "new") {
      guideStep = onboarding;
    }
  }
  const guideAnchor = guideStep === "folder" && !leftPanelOpen ? "sidebar" : guideStep;
  const guideContent = {
    sidebar: { title: "firstRunTitle", body: "folderGuideSidebarBody" },
    folder: { title: "firstRunTitle", body: isTauri() ? "firstRunBody" : "firstRunDemoBody" },
    grid: { title: "folderGuideGridTitle", body: "folderGuideGridBody" },
    loupe: { title: "folderGuideLoupeTitle", body: "folderGuideLoupeBody" },
    inspector: { title: "folderGuideInspectorTitle", body: "folderGuideInspectorBody" },
  } as const;
  const nextGuideStep = guideStep && (guideStep !== "folder" || activeSession) ? NEXT_GUIDE_STEP[guideStep] : undefined;

  if (videoId != null) return <Loupe videoId={videoId} t={t} onBack={() => {
    setVideoId(undefined);
    void closeVideo(videoId).catch(reason => setError(String(reason)));
  }} />;

  return (
    <GlobalPeopleContext.Provider value={globalPeople}>
    <div
      ref={appShellRef}
      data-guide-target={guideAnchor}
      className={`app-shell ${peopleMode ? "app-shell--people" : ""} ${leftPanelOpen ? "" : "sidebar-collapsed"} ${inspectorOpen && !(peopleMode && globalPeople.surface === "library") ? "" : "inspector-collapsed"}`}
      style={{
        "--left-panel-width": `${peopleMode ? Math.max(280, leftPanelWidth) : leftPanelWidth}px`,
        "--inspector-width": `${displayedInspectorWidth}px`,
      } as CSSProperties}
    >
      <Sidebar
        peopleModuleVisible={peopleModuleVisible}
        revealRequest={folderReveal}
        mode={sidebarMode}
        tagPanel={<TagBrowseSidebar browse={tagBrowse} t={t} />}
        tagCount={tagBrowse.tree?.count}
        onModeChange={(mode) => { setSidebarMode(mode); if (mode === "people") globalPeople.openLibrary(); }}
        globalPeoplePanel={<GlobalPeoplePanel key={currentPath} sessionId={activeSession?.id} activeAsset={activeAsset} selectedAssetPaths={view === "grid" ? selectedPaths : undefined} />}
        globalPeopleCount={globalPeople.people.length}
        sessions={sortedSessions}
        total={total}
        folderRestoreStates={folderRestoreStates}
        onRetryRoot={handleRetryRoot}
        onRemoveRoot={handleRemoveRoot}
        onRelocateRoot={handleRelocateRoot}
        activeSession={activeSession}
        currentPath={currentPath}
        rootPageLoading={currentPath === activeRootPath &&
          (progressivelyFilterMetadata ? progressiveMetadataQuery : assetsQuery).isLoading}
        onOpen={handleOpen}
        onNavigate={(session, path) => { handleNavigate(session, path); if (peopleMode) globalPeople.setSurface("folder"); }}
        onRemove={handleRemove}
        onTrashFolder={(session, path) => void handleTrashFolder(session, path)}
        onCopyFolderPath={(session, path, relative) => void handleCopyPath(session.rootPath, path, relative)}
        onOpenInFileManager={(path) => void handleOpenInFileManager(path)}
        onMigrateFolder={isTauri() ? (session, entry) => void chooseMigrationDestination(session, entry) : undefined}
        migrationBusy={migrationBusy}
        onRefresh={handleRefresh}
        onRetrySearch={retrySearch}
        isRefreshing={isRefreshing || restoringFolders}
        onSettings={toggleSettings}
        folderSort={folderSort}
        onFolderSortChange={handleFolderSortChange}
        folderDragEnabled={folderDragEnabled && !restoringFolders}
        onFolderDragEnabledChange={handleFolderDragEnabledChange}
        onReorderFolders={(rootPaths) => void handleReorderFolders(rootPaths)}
        t={t}
      />
      <ResizeHandle
        axis="x"
        className="resize-handle--left"
        cssVariable="--left-panel-width"
        defaultValue={LAYOUT_SIZE_LIMITS.leftPanel.defaultValue}
        direction={1}
        label={t("resizeLeftPanel")}
        max={LAYOUT_SIZE_LIMITS.leftPanel.max}
        min={LAYOUT_SIZE_LIMITS.leftPanel.min}
        onCommit={setLeftPanelWidth}
        targetRef={appShellRef}
        value={leftPanelWidth}
      />
      <section className={`workspace ${tagsMode ? "workspace--tags" : peopleLibraryOpen ? "workspace--people-library" : ""}`}>
        {tagsMode ? <>
          <TagWorkspaceToolbar browse={tagBrowse} t={t} />
          {tagDisplayError ? (
            <div className="workspace-error" role="alert"><strong>{tagDisplayError}</strong>
              <Button onClick={activateTagMedia}>{t("retry")}</Button>
            </div>
          ) : tagBrowse.error && !tagBrowse.total && !tagBrowse.held ? (
            <div className="workspace-error" role="alert"><strong>{String(tagBrowse.error)}</strong>
              <Button onClick={tagBrowse.retry}>{t("retry")}</Button>
            </div>
          ) : !tagMediaReady || tagBrowse.loading && !tagBrowse.held ? (
            <div className="workspace-loading" role="status"><Aperture size={24} />{t("loading")}</div>
          ) : !tagBrowse.total && !tagBrowse.held ? (
            <div className="workspace-empty"><strong>{t("tagQueryEmpty")}</strong></div>
          ) : (
            <AssetBrowser
              key={tagBrowse.scope}
              assets={tagBrowse.assets}
              folders={tagBrowse.folders}
              onOpenFolder={openTagFolder}
              onLocateInBrowse={locateResult}
              heldAsset={tagBrowse.held?.asset}
              heldIndex={tagBrowse.held?.index}
              gridPosition={gridPosition}
              deletionMode={tagSession?.deletionMode ?? "trash"}
              loupeStatusTarget={loupeStatusTarget}
              total={tagBrowse.total}
              photoCount={tagBrowse.photoCount}
              view={view === "loupe" && (tagBrowse.active || tagBrowse.held || tagBrowse.assets.length) ? "loupe" : "grid"}
              hasNextPage={tagBrowse.hasNextPage}
              isFetchingNextPage={tagBrowse.isFetchingNextPage}
              fetchNextPage={tagBrowse.fetchNextPage}
              onTrashAssets={(targets) => {
                const replacement = replacementAssetIdAfterRemovals(tagBrowse.assets, targets.map((asset) => asset.id), activeId);
                deletion.enqueue(targets, () => handleTrashAssets(targets, { session: tagSession, directory: tagDirectory }));
                if (replacement) select(replacement); else { clearSelection(); setView("grid"); }
              }}
              onCopyAssetPath={(asset, relative) => void handleCopyPath(tagRoot ?? "", asset.path, relative)}
              onOpenExternal={handleOpenExternal}
              onOpenInFileManager={(path) => void handleOpenInFileManager(path)}
              t={t}
            />
          )}
        </> : peopleMode && globalPeople.surface === "library" ? <PeopleLibrary key={globalPeople.libraryVisit} onOpenFolder={openPersonFolder} /> : <><Toolbar videosOnly={videosOnly} onToggleVideos={() => {
          setVideosOnly(!videosOnly);
          setView("grid");
          if (!videosOnly) {
            setTupleFilter(undefined);
            useWorkspaceStore.setState({ tagPresence: "all", minimumRating: undefined, colorLabels: [], pickLabels: [], tagIds: [] });
          }
        }} onOpenVideo={nativeVideoSupported() ? () => void chooseVideo() : undefined} total={total} loading={assetsLoading || assetsQuery.isFetching || !activeSession && restoringFolders} t={t} />
        {!activeSession ? (
          <div className="workspace-empty">
            {restoringFolders ? <>
              <FolderPlus size={29} strokeWidth={1.4} aria-hidden="true" />
              <strong>{t("restoringFolders")}</strong>
              <span>{t("restoringFoldersBody")}</span>
            </> : <>
              <strong>{t("noFolderTitle")}</strong>
              <Button onClick={handleOpen}>{t("chooseFolder")}</Button>
            </>}
          </div>
        ) : waitingForBrowseMedia || assetsLoading && !resultData && !retainingReview ? (
          <div className="workspace-loading" role="status"><Aperture size={24} aria-hidden="true" />
            {searching ? t("searchingMedia") : <>{t(readingFilterMetadata ? "readingFilterMetadata" : "scanningFolder")} {currentPath?.split(/[\\/]/).pop() || activeSession.displayName}…</>}
            {!searching && currentBrowseProgress && <span>{t("browseDiscovered")} {currentBrowseProgress.discoveredCount.toLocaleString()} {t("mediaFiles")}</span>}
          </div>
        ) : assetsError && (!resultsLoaded || progressivelyFilterMetadata && assets.length === 0) ? (
          <div className="workspace-error is-selectable">
            <CircleAlert size={24} />
            <strong>{String(assetsError)}</strong>
            {progressivelyFilterMetadata
              ? <button onClick={retryAssets}>{t("retry")}</button>
              : <button onClick={handleOpen}><FolderPlus size={15} />{t("openFolder")}</button>}
          </div>
        ) : emptySearch && searchFeedback ? searchFeedback
        : emptySearch && !assetsQuery.isFetching && !assetsError && (tupleFilter || searching) ? (
          <div className="workspace-empty">
            <SearchX size={28} strokeWidth={1.5} aria-hidden="true" />
            <strong>{t("noSearchResults")}</strong>
            <Button size="small" onClick={() => { clearSearch(); setTupleFilter(undefined); }}>
              {t(tupleFilter ? "clearSearchAndPeople" : "clearSearchTags")}
            </Button>
          </div>
        ) : (
          <AssetBrowser
            sessionId={activeSession.id}
            searchBasePath={activeScope === "root" ? activeRootPath : activeScope === "subtree" ? currentPath : undefined}
            onLocateInBrowse={activeScope !== "folder" ? locateResult : undefined}
            assets={displayedAssets}
            viewport={display.viewport}
            gridPosition={gridPosition}
            locatedPhoto={locatedPhoto}
            heldAsset={heldReviewAsset}
            deletionMode={activeSession.deletionMode}
            loupeStatusTarget={loupeStatusTarget}
            restoringActiveId={migrationFocus ?? (filteredFocusAction === "none" ? undefined : filteredFocusRestoreId)}
            total={total}
            view={view}
            hasNextPage={progressivelyFilterMetadata ? false : assetsQuery.hasNextPage}
            isFetchingNextPage={progressivelyFilterMetadata
              ? progressiveWorkPending
              : viewport?.busy ?? assetsQuery.isFetchingNextPage}
            fetchNextPage={fetchNextAssetsPage}
            onTrashAssets={(targets) => {
              const replacementId = replacementAssetIdAfterRemovals(assets, targets.map(asset => asset.id), activeId);
              deletion.enqueue(targets, () => handleTrashAssets(targets));
              if (replacementId) select(replacementId);
              else clearSelection();
            }}
            onCopyAssetPath={(asset, relative) => void handleCopyPath(activeSession.rootPath, asset.path, relative)}
            onOpenExternal={handleOpenExternal}
            onOpenInFileManager={(path) => void handleOpenInFileManager(path)}
            t={t}
          />
        )}
        {!emptySearch && searchFeedback}
        </>}
        {tagsMode ? <footer className="statusbar">
          <div className="statusbar__asset">
            <span className="statusbar__asset-path" title={tagBrowse.active?.path ?? tagBrowse.held?.asset.path ?? tagDirectory}>
              {tagBrowse.active?.path ?? tagBrowse.held?.asset.path ?? tagDirectory}
            </span>
            <span className="statusbar__preview" ref={setLoupeStatusTarget} role="status" />
          </div>
          {notice?.kind === "error" ? <span role="alert" title={notice.message}>{notice.message}</span> : null}
          {tagBrowse.error && tagBrowse.total ? <button onClick={tagBrowse.retry}>{t("retry")}</button> : null}
          <span>{tagBrowse.activeIndex < 0 ? "–" : (tagBrowse.activeIndex + 1).toLocaleString()} / {tagBrowse.photoCount.toLocaleString()} {t("photos")}</span>
        </footer> : peopleMode && globalPeople.surface === "library" ? <footer className="statusbar"><span>全局人物库 · 跨文件夹的人工确认记录</span>
          {migrationRecords?.length ? <FolderMigrationStatus records={migrationRecords} onRestore={setRestoreMigration} t={t} /> : null}
          <span>{globalPeople.people.length} 位人物</span></footer> : <footer className="statusbar">
          <div className="statusbar__asset">
            <span className="statusbar__asset-path" title={statusPath}>
              <i className="status-dot" aria-hidden="true" />
              <span className="statusbar__asset-directory">{statusDirectory}</span>
              {statusName ? <span className="statusbar__asset-filename">{statusName}</span> : null}
            </span>
            <span className="statusbar__preview" ref={setLoupeStatusTarget} role="status" />
          </div>
          {notice ? (
            <span className={`statusbar__notice statusbar__notice--${notice.kind}`}>
              <button
                className="statusbar__notice-toggle"
                onClick={() => setNoticeExpanded((expanded) => !expanded)}
                aria-expanded={noticeExpanded}
                title={notice.message}
              >
                {notice.kind === "error" ? <CircleAlert size={11} /> : null}
                <span>{notice.message}</span>
              </button>
              {noticeExpanded ? (
                <span className="statusbar__notice-panel is-selectable" role="status">
                  <span>{notice.message}</span>
                  {notice.detail ? <span className="statusbar__notice-detail">{notice.detail}</span> : null}
                  {notice.retry ? (
                    <button
                      className="statusbar__notice-action"
                      onClick={() => void retryFailedImports()}
                    >{t("importRetry")}</button>
                  ) : null}
                  {notice.kind === "error" ? (
                    <button
                      className="statusbar__notice-dismiss"
                      onClick={dismissStatusNotice}
                      aria-label={t("dismissNotice")}
                      title={t("dismissNotice")}
                    >×</button>
                  ) : null}
                </span>
              ) : null}
            </span>
          ) : null}
          {migrationRecords?.length ? <FolderMigrationStatus records={migrationRecords} onRestore={setRestoreMigration} t={t} /> : null}
          <span>{assetsLoading || !activeSession && restoringFolders ? t("loading") : `${activeOrdinal === undefined ? "–" : activeOrdinal.toLocaleString()} / ${total.toLocaleString()} ${t(videosOnly ? "videoFiles" : assets.some(asset => asset.kind === "video") ? "mediaFiles" : "photos")}`}</span>
          <span className="statusbar__thumbnail-controls">
            <button
              className={`statusbar__burst-toggle ${burstGroupingEnabled ? "is-active" : ""}`}
              onClick={toggleBurstGrouping}
              title={t(burstGroupingEnabled ? "disableBurstGrouping" : "enableBurstGrouping")}
              aria-label={t("burstGrouping")}
              aria-pressed={burstGroupingEnabled}
            >
              <Layers2 size={14} />
            </button>
            <span
              className="statusbar__thumbnail-orientation"
              role="group"
              aria-label={t("thumbnailOrientation")}
            >
              <button
                className={thumbnailOrientation === "landscape" ? "is-active" : ""}
                onClick={() => setThumbnailOrientation("landscape", activeRootPath)}
                title={t("landscapePriority")}
                aria-label={t("landscapePriority")}
              >
                <RectangleHorizontal size={14} />
              </button>
              <button
                className={thumbnailOrientation === "portrait" ? "is-active" : ""}
                onClick={() => setThumbnailOrientation("portrait", activeRootPath)}
                title={t("portraitPriority")}
                aria-label={t("portraitPriority")}
              >
                <RectangleVertical size={14} />
              </button>
            </span>
          </span>
          <span>{selectedIds.length} {t("selected")}</span>
        </footer>}
      </section>
      <ResizeHandle
        axis="x"
        className="resize-handle--right"
        cssVariable="--inspector-width"
        defaultValue={LAYOUT_SIZE_LIMITS.inspector.defaultValue}
        direction={-1}
        label={t("resizeInspector")}
        max={inspectorMax}
        min={LAYOUT_SIZE_LIMITS.inspector.min}
        onCommit={setInspectorWidth}
        targetRef={appShellRef}
        value={displayedInspectorWidth}
      />
      <Inspector
        asset={inspectorAsset}
        hasVideo={!tagsMode && selectedAssets.some(asset => asset.kind === "video")}
        selectedPaths={selectedPaths}
        t={t}
      />
      {!tagsMode && !waitingForBrowseMedia && (progressivelyFilterMetadata ? progressiveMetadataQuery.isSuccess : assetsQuery.isSuccess) &&
      activeSession && currentPath ? (
        <BackgroundPreviewPreloader
          key={`${activeSession.id}:${currentPath}`}
          pages={preloadPages}
        />
      ) : null}
      {!isTauri() ? <span className="demo-pill">{t("demoHint")}</span> : null}
      <ImportOverlay
        visible={dropState.visible}
        folderNames={dropState.folderNames}
        itemCount={dropState.itemCount}
        t={t}
      />
      <div className="toaster" aria-live="polite">
        {!settingsOpen && inputConfig?.issues[0] && (
          <Toast tone="danger" actionLabel={t("settingsShortcuts")} onAction={() => openSettings("shortcuts")}>
            {inputConfig.issues[0]}<br />{t("shortcutFileRejected")}
          </Toast>
        )}
        <TagDeletionToasts t={t} />
        {deletion.pending.filter(request => !request.expired).map(request => (
          <Toast key={request.id} actionLabel={t("undoDeletion")} onAction={() => deletion.undo(request.id)}>
            {t("deletionPending").replace("{count}", String(request.assets.length))}
          </Toast>
        ))}
      </div>
      {guideStep && guideAnchor ? (
        <FolderGuide shellRef={appShellRef} anchor={guideAnchor} {...guideContent[guideAnchor]}
          action={nextGuideStep ? {
            label: nextGuideStep === "done" ? "folderGuideFinish" : "folderGuideNext",
            run: () => setOnboarding(nextGuideStep),
          } : undefined}
          onSkip={() => setOnboarding("done")} t={t} />
      ) : null}
      {restoreMigration ? <Dialog open role="alertdialog" initialFocusRef={restoreMigrationCancel} dismissOnOutsideClick={false}
        onOpenChange={open => { if (!open) setRestoreMigration(undefined); }}
        title={t("folderMigrationRestore")}
        description={t("folderMigrationRestoreConfirm").replace("{recovery}", () => restoreMigration.recovery ?? "")
          .replace("{source}", () => restoreMigration.source)}>
        <div className={dialogActions.actions}>
          <Button ref={restoreMigrationCancel} onClick={() => setRestoreMigration(undefined)}>{t("cancel")}</Button>
          <Button variant="primary" disabled={migrationBusy} onClick={() => void confirmMigrationRestore()}>{t("folderMigrationRestore")}</Button>
        </div>
      </Dialog> : null}
      {migrationRequest ? <Dialog open role="alertdialog" dismissOnOutsideClick
        onOpenChange={open => { if (!open) setMigrationRequest(undefined); }}
        title={t("folderMigration")}
        description={t("folderMigrationConfirm").replace("{source}", () => migrationRequest.source)
          .replace("{destination}", () => migrationRequest.destinationParent.replace(/[\\/]+$/, "")
            + (migrationRequest.destinationParent.includes("\\") ? "\\" : "/") + migrationRequest.name)}>
        <div className={dialogActions.actions}>
          <Button onClick={() => setMigrationRequest(undefined)}>{t("cancel")}</Button>
          <Button variant="primary" onClick={() => void confirmMigration()}>{t("folderMigrationStart")}</Button>
        </div>
      </Dialog> : null}
      {settingsOpen ? <SettingsPanel t={t} activeAsset={assets.find((asset) => asset.id === activeId)} onResetFolderGuide={resetOnboarding} /> : null}
      {perfScenario ? (
        <PerfHarness
          scenario={perfScenario}
          session={activeSession}
          assets={assets}
          assetsLoading={assetsQuery.isLoading}
          onOpenPath={openPath}
        />
      ) : null}
    </div>
    </GlobalPeopleContext.Provider>
  );
}
