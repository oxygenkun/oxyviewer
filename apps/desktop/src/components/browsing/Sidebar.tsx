import { queryOptions, useMutation, useQueries, useQueryClient, type UseQueryResult } from "@tanstack/react-query";
import {
  ChevronDown,
  ChevronRight,
  CircleAlert,
  Copy,
  Crosshair,
  FileInput,
  Folder,
  FolderInput,
  FolderOpen,
  GripVertical,
  Images,
  ListCollapse,
  LoaderCircle,
  Plus,
  RefreshCw,
  Search,
  Settings,
  Trash2,
  Tags,
  Users,
  X,
} from "lucide-react";
import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { createPortal } from "react-dom";
import { collapseDirectoryTree, getDirectoryTree, searchDirectories, setDirectoryExpanded } from "@/lib/api";
import {
  acceptDirectoryTreeSnapshot,
  directoryTreePlaceholder,
  directoryRevealStep,
} from "@/lib/projection/directoryTreeProjection";
import { buildDirectorySearchTree, type DirectorySearchTreeNode } from "@/lib/browse/directorySearchTree";
import {
  moveFolderRelative,
  type FolderDropPlacement,
  type FolderSort,
} from "@/lib/browse/folderOrdering";
import type { SidebarMode } from "@/store";
import type { MessageKey } from "@/lib/i18n";
import type { FolderRestoreState } from "@/lib/browse/folderRestoration";
import { isSameOrDescendantPath, platformFileManager } from "@/lib/browse/folderPaths";
import type { DirectorySearchResult, DirectorySummary, DirectoryTreeNode, DirectoryTreeSnapshot, FolderSession } from "@/types";
import { Button } from "@/components/ui/Button";
import { ConfirmTrashDialog } from "@/components/overlay/ConfirmTrashDialog";
import { FolderMetadataSyncDialog } from "@/components/overlay/FolderMetadataSyncDialog";
import { useFolderMetadataSync } from "@/lib/hooks/useFolderMetadataSync";
import { useAvailableUpdate } from "@/lib/hooks/useReleaseUpdates";
import { FolderNameButton } from "./FolderNameButton";
import { UnavailableFolder } from "./UnavailableFolder";
import type { RootRelocationPlan } from "@/types";
import { FolderSettingsMenu } from "./FolderSettingsMenu";

interface SidebarProps {
  revealRequest?: { sessionId: string; path: string };
  globalPeoplePanel?: ReactNode;
  globalPeopleCount?: number;
  mode: SidebarMode;
  tagPanel: ReactNode;
  tagCount?: number;
  peopleModuleVisible?: boolean;
  onModeChange: (mode: SidebarMode) => void;
  sessions: FolderSession[];
  total?: number;
  folderRestoreStates?: FolderRestoreState[];
  onRetryRoot: (path: string) => Promise<void>;
  onRemoveRoot: (path: string) => Promise<void>;
  onRelocateRoot: (plan: RootRelocationPlan) => Promise<void>;
  activeSession?: FolderSession;
  currentPath?: string;
  rootPageLoading: boolean;
  onOpen: () => void;
  onNavigate: (session: FolderSession, path: string) => void;
  onRemove: (session: FolderSession) => void;
  onTrashFolder: (session: FolderSession, path: string) => void;
  onCopyFolderPath: (session: FolderSession, path: string, relative: boolean) => void;
  onOpenInFileManager: (path: string) => void;
  onMigrateFolder?: (session: FolderSession, entry: DirectorySummary) => void;
  migrationBusy?: boolean;
  onRefresh: () => void;
  onRetrySearch: (session: FolderSession) => Promise<void>;
  isRefreshing: boolean;
  onSettings: () => void;
  folderSort: FolderSort;
  onFolderSortChange: (sort: FolderSort) => void;
  folderDragEnabled: boolean;
  onFolderDragEnabledChange: (enabled: boolean) => void;
  onReorderFolders: (rootPaths: string[]) => void;
  t: (key: MessageKey) => string;
}

const FILE_MANAGER_LABEL = {
  finder: "openInFinder",
  windowsExplorer: "openInWindowsExplorer",
  generic: "openInFileManager",
} as const satisfies Record<ReturnType<typeof platformFileManager>, MessageKey>;

interface DirectoryNodeProps {
  session: FolderSession;
  node: DirectoryTreeNode;
  currentPath?: string;
  depth: number;
  onNavigate: (session: FolderSession, path: string) => void;
  onExpandedChange: (session: FolderSession, path: string, expanded: boolean) => void;
  onContextMenu: (event: React.MouseEvent, session: FolderSession, entry: DirectorySummary) => void;
  onRemove?: (session: FolderSession) => void;
  removeLabel: string;
  dragLabel?: string;
  rootDraggable?: boolean;
  onRootPointerDown?: React.PointerEventHandler<HTMLButtonElement>;
}

function DirectoryNode({
  session,
  node,
  currentPath,
  depth,
  onNavigate,
  onExpandedChange,
  onContextMenu,
  onRemove,
  removeLabel,
  dragLabel,
  rootDraggable = false,
  onRootPointerDown,
}: DirectoryNodeProps) {
  const { entry, expanded, children } = node;
  const isActive = currentPath === entry.path;
  const isAncestor = !isActive && !!currentPath && isSameOrDescendantPath(entry.path, currentPath);
  const loading = expanded && children === null;

  return (
    <div className="directory-node">
      <div
        className={`tree-row tree-row--directory ${isActive ? "tree-row--active" : ""} ${isAncestor ? "tree-row--ancestor" : ""}`}
        style={{ "--tree-indent": `${depth * 13}px` } as React.CSSProperties}
        onContextMenu={(event) => onContextMenu(event, session, entry)}
      >
        {rootDraggable ? (
          <button
            className="tree-row__drag-handle"
            type="button"
            title={dragLabel}
            aria-label={dragLabel}
            onPointerDown={onRootPointerDown}
          >
            <GripVertical size={13} />
          </button>
        ) : null}
        <button
          className="tree-row__toggle"
          disabled={!entry.hasChildren && !loading}
          onClick={() => onExpandedChange(session, entry.path, !expanded)}
          aria-label={entry.hasChildren || loading
            ? expanded ? "Collapse folder" : "Expand folder"
            : undefined}
        >
          {loading ? (
            <LoaderCircle className="tree-row__loader" size={12} />
          ) : entry.hasChildren ? (
            expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} />
          ) : (
            <span />
          )}
        </button>
        <FolderNameButton
          className="tree-row__main"
          onClick={() => {
            onNavigate(session, entry.path);
            if (entry.hasChildren && !expanded) onExpandedChange(session, entry.path, true);
          }}
          title={entry.path}
        >
          {isActive ? <FolderOpen size={15} /> : <Folder size={15} />}
          <span>{entry.name}</span>
          {isActive ? <i /> : null}
        </FolderNameButton>
        {onRemove ? (
          <button
            className="tree-row__remove"
            onClick={() => onRemove(session)}
            title={removeLabel}
            aria-label={`${removeLabel}: ${entry.name}`}
          >
            <X size={12} />
          </button>
        ) : null}
      </div>
      {expanded ? (
        <div className="directory-node__children">
          {(children ?? []).map((child) => (
            <DirectoryNode
              key={child.entry.path}
              session={session}
              node={child}
              currentPath={currentPath}
              depth={depth + 1}
              onNavigate={onNavigate}
              onExpandedChange={onExpandedChange}
              onContextMenu={onContextMenu}
              removeLabel={removeLabel}
            />
          ))}
        </div>
      ) : null}
    </div>
  );
}

function SearchDirectoryNode({
  session,
  node,
  currentPath,
  depth,
  search,
  onNavigate,
  onContextMenu,
}: {
  session: FolderSession;
  node: DirectorySearchTreeNode;
  currentPath?: string;
  depth: number;
  search: string;
  onNavigate: (session: FolderSession, path: string) => void;
  onContextMenu: (event: React.MouseEvent, session: FolderSession, entry: DirectorySummary) => void;
}) {
  const [expanded, setExpanded] = useState(true);
  const hasChildren = node.children.length > 0;
  const isActive = currentPath === node.entry.path;

  return (
    <div className="directory-node">
      <div
        className={`tree-row tree-row--directory tree-row--search ${isActive ? "tree-row--active" : ""} ${node.matched ? "tree-row--match" : ""}`}
        style={{ "--tree-indent": `${depth * 13}px` } as React.CSSProperties}
        onContextMenu={(event) => onContextMenu(event, session, node.entry)}
      >
        <button
          className="tree-row__toggle"
          disabled={!hasChildren}
          onClick={() => setExpanded((open) => !open)}
          aria-label={expanded ? "Collapse folder" : "Expand folder"}
        >
          {hasChildren ? expanded ? <ChevronDown size={13} /> : <ChevronRight size={13} /> : <span />}
        </button>
        <FolderNameButton
          className="tree-row__main"
          onClick={(event) => {
            event.currentTarget.focus({ preventScroll: true });
            onNavigate(session, node.entry.path);
          }}
          title={node.entry.path}
        >
          {isActive ? <FolderOpen size={15} /> : <Folder size={15} />}
          <HighlightedDirectoryName name={node.entry.name} search={node.matched ? search : ""} />
          {isActive ? <i /> : null}
        </FolderNameButton>
      </div>
      {expanded ? (
        <div className="directory-node__children">
          {node.children.map((child) => (
            <SearchDirectoryNode
              key={child.entry.path}
              session={session}
              node={child}
              currentPath={currentPath}
              depth={depth + 1}
              search={search}
              onNavigate={onNavigate}
              onContextMenu={onContextMenu}
            />
          ))}
        </div>
      ) : null}
    </div>
  );
}

function HighlightedDirectoryName({ name, search }: { name: string; search: string }) {
  if (!search) return <span>{name}</span>;
  const start = name.toLocaleLowerCase().indexOf(search.toLocaleLowerCase());
  if (start < 0) return <span>{name}</span>;
  const end = start + search.length;
  return (
    <span>
      {name.slice(0, start)}
      <mark>{name.slice(start, end)}</mark>
      {name.slice(end)}
    </span>
  );
}

function FolderSearchRoot({
  session, query, search, currentPath, onNavigate, onContextMenu, onRetrySearch, t,
}: Pick<SidebarProps, "onNavigate" | "currentPath" | "onRetrySearch" | "t"> & {
  session: FolderSession;
  query: UseQueryResult<DirectorySearchResult>;
  search: string;
  onContextMenu: DirectoryNodeProps["onContextMenu"];
}) {
  const matches = query.data?.matches;
  const tree = useMemo(() => matches?.length ? buildDirectorySearchTree(
    { path: session.rootPath, name: session.displayName, hasChildren: true },
    matches,
  ) : undefined, [matches, session.displayName, session.rootPath]);
  const indexFailed = query.data?.status === "failed";
  const retry = useMutation({
    mutationFn: async () => {
      if (indexFailed) await onRetrySearch(session);
      else await query.refetch();
    },
  });
  const error = retry.error ?? query.error ?? query.data?.error;
  return <>
    {tree && <SearchDirectoryNode session={session} node={tree} currentPath={currentPath}
      depth={0} search={search} onNavigate={onNavigate} onContextMenu={onContextMenu} />}
    {(indexFailed || query.isError) && (
      <div className="folder-search__state folder-search__failure" title={session.rootPath}>
        <span><CircleAlert size={14} className="search-warning" aria-hidden="true" />{session.displayName} · {t(indexFailed ? "folderIndexFailed" : "folderSearchFailed")}
          {error && <small>{String(error)}</small>}
        </span>
        <Button size="small" loading={retry.isPending} disabled={query.isFetching}
          aria-label={`${t("retry")} · ${session.rootPath}`} onClick={() => retry.mutate()}>{t("retry")}</Button>
      </div>
    )}
  </>;
}

export function Sidebar({
  globalPeoplePanel,
  globalPeopleCount,
  mode,
  tagPanel,
  tagCount,
  peopleModuleVisible = true,
  onModeChange,
  sessions,
  total = 0,
  folderRestoreStates = [],
  onRetryRoot, onRemoveRoot, onRelocateRoot,
  activeSession,
  currentPath,
  rootPageLoading,
  revealRequest,
  onOpen,
  onNavigate,
  onRemove,
  onTrashFolder,
  onCopyFolderPath,
  onOpenInFileManager,
  onMigrateFolder,
  migrationBusy,
  onRefresh,
  onRetrySearch,
  isRefreshing,
  onSettings,
  folderSort,
  onFolderSortChange,
  folderDragEnabled,
  onFolderDragEnabledChange,
  onReorderFolders,
  t,
}: SidebarProps) {
  const peopleMode = mode === "people";
  const tagsMode = mode === "tags";
  const availableUpdate = useAvailableUpdate();
  const settingsLabel = availableUpdate
    ? `${t("settings")} · ${t("aboutUpdateAvailable").replace("{version}", availableUpdate.latestVersion)}`
    : t("settings");
  const queryClient = useQueryClient();
  const metadataSync = useFolderMetadataSync(t);
  const [searchOpen, setSearchOpen] = useState(false);
  const [peopleFoldersOpen, setPeopleFoldersOpen] = useState(false);
  const [personFolderShare, setPersonFolderShare] = useState(() => {
    const saved = Number(window.localStorage.getItem("oxyviewer.personFolderShare"));
    return saved >= 15 && saved <= 75 ? saved : 35;
  });
  const sidebarRef = useRef<HTMLElement>(null);
  const folderResizeRef = useRef<{ pointerId: number; startY: number; startShare: number } | null>(null);
  const [search, setSearch] = useState("");
  const [debouncedSearch, setDebouncedSearch] = useState("");
  const searchInputRef = useRef<HTMLInputElement>(null);
  const folderTreeRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    const container = folderTreeRef.current;
    if (!container) return;
    let idleTimer: number | undefined;
    const onScroll = () => {
      container.classList.add("is-scrolling");
      window.clearTimeout(idleTimer);
      idleTimer = window.setTimeout(() => container.classList.remove("is-scrolling"), 800);
    };
    container.addEventListener("scroll", onScroll, { passive: true });
    return () => {
      container.removeEventListener("scroll", onScroll);
      window.clearTimeout(idleTimer);
      container.classList.remove("is-scrolling");
    };
  }, []);
  const [sortMenuOpen, setSortMenuOpen] = useState(false);
  const [contextMenu, setContextMenu] = useState<{
    session: FolderSession;
    entry: DirectorySummary;
    x: number;
    y: number;
  }>();
  const contextMenuRef = useRef<HTMLDivElement>(null);
  useLayoutEffect(() => {
    if (!contextMenu || !contextMenuRef.current) return;
    const bounds = contextMenuRef.current.getBoundingClientRect();
    const x = Math.max(8, Math.min(contextMenu.x, window.innerWidth - bounds.width - 8));
    const y = Math.max(8, Math.min(contextMenu.y, window.innerHeight - bounds.height - 8));
    if (x !== contextMenu.x || y !== contextMenu.y) setContextMenu({ ...contextMenu, x, y });
  }, [contextMenu]);
  const [pendingTrash, setPendingTrash] = useState<{
    session: FolderSession;
    entry: DirectorySummary;
  }>();
  const [draggedRoot, setDraggedRoot] = useState<string>();
  const [dropTargetRoot, setDropTargetRoot] = useState<string>();
  const [dropPlacement, setDropPlacement] = useState<FolderDropPlacement>();
  const [dragOrder, setDragOrder] = useState<string[]>();
  const [dragPreview, setDragPreview] = useState<{
    left: number;
    top: number;
    width: number;
    height: number;
    pointerOffsetY: number;
    name: string;
  }>();
  const draggedRootRef = useRef<string | undefined>(undefined);
  const dragOrderRef = useRef<string[] | undefined>(undefined);
  const dragPointerIdRef = useRef<number | undefined>(undefined);
  const normalizedSearch = debouncedSearch.trim();
  const searchActive = !tagsMode && (!peopleMode || peopleFoldersOpen) && searchOpen && search.trim().length > 0;
  const waitingForDebounce = searchActive && search.trim() !== normalizedSearch;
  const searchQueries = useQueries({
    queries: !searchActive || waitingForDebounce ? [] : sessions.map((session) => queryOptions({
      queryKey: ["directory-search", session.id, normalizedSearch],
      meta: { rootPath: session.rootPath },
      queryFn: async ({ signal }) => {
        const result = await searchDirectories(session.id, normalizedSearch);
        // Native IPC cannot be interrupted. Discard results after the query loses its observer.
        signal.throwIfAborted();
        return result;
      },
      refetchInterval: ({ state }) =>
        state.status === "success" && state.data?.status === "indexing" ? 1000 : false,
      retry: false,
      staleTime: Infinity,
    })),
  });
  const directoryTreeQueries = useQueries({
    queries: sessions.map((session) => ({
      queryKey: ["directory-tree", session.id],
      queryFn: async () => {
        const incoming = await getDirectoryTree(session);
        const current = queryClient.getQueryData<DirectoryTreeSnapshot>([
          "directory-tree",
          session.id,
        ]);
        return acceptDirectoryTreeSnapshot(current, incoming);
      },
      enabled: !tagsMode,
      placeholderData: directoryTreePlaceholder(session),
      staleTime: Infinity,
    })),
  });
  const initializedTreeSessionsRef = useRef(new Set<string>());
  const syncDirectoryTree = useCallback((snapshot: DirectoryTreeSnapshot) => {
    queryClient.setQueryData<DirectoryTreeSnapshot>(
      ["directory-tree", snapshot.sessionId],
      (current) => acceptDirectoryTreeSnapshot(current, snapshot),
    );
  }, [queryClient]);
  const changeDirectoryExpansion = useCallback((
    session: FolderSession,
    path: string,
    expanded: boolean,
  ) => {
    if (path === session.rootPath) initializedTreeSessionsRef.current.add(session.id);
    void queryClient.cancelQueries({ queryKey: ["directory-tree", session.id] })
      .then(() => setDirectoryExpanded(session.id, path, expanded))
      .then(syncDirectoryTree)
      .catch(() => queryClient.invalidateQueries({ queryKey: ["directory-tree", session.id] }));
  }, [queryClient, syncDirectoryTree]);

  const activeTreeQueryIndex = activeSession
    ? sessions.findIndex((session) => session.id === activeSession.id)
    : -1;
  const activeTreeQuery = directoryTreeQueries[activeTreeQueryIndex];
  const wasSearchActiveRef = useRef(false);
  const revealSelectionRef = useRef<{
    sessionId: string;
    path: string;
    requested: Set<string>;
  } | undefined>(undefined);
  const [revealNonce, setRevealNonce] = useState(0);
  const handledReveal = useRef<SidebarProps["revealRequest"]>(undefined);
  useEffect(() => {
    if (!revealRequest || handledReveal.current === revealRequest
      || revealRequest.sessionId !== activeSession?.id || revealRequest.path !== currentPath) return;
    setPeopleFoldersOpen(true);
    setSearchOpen(false);
    setSearch("");
    setDebouncedSearch("");
    if (searchActive) return;
    handledReveal.current = revealRequest;
    revealSelectionRef.current = { ...revealRequest, requested: new Set() };
    setRevealNonce(nonce => nonce + 1);
  }, [revealRequest, activeSession?.id, currentPath, searchActive]);
  useEffect(() => {
    if (wasSearchActiveRef.current && !searchActive && activeSession && currentPath) {
      revealSelectionRef.current = {
        sessionId: activeSession.id,
        path: currentPath,
        requested: new Set(),
      };
    }
    wasSearchActiveRef.current = searchActive;
    const reveal = revealSelectionRef.current;
    if (!reveal) return;
    if (searchActive || reveal.sessionId !== activeSession?.id || reveal.path !== currentPath) {
      revealSelectionRef.current = undefined;
      return;
    }
    if ((peopleMode && !peopleFoldersOpen) || !activeTreeQuery?.isFetched || !activeTreeQuery.data) return;
    const step = directoryRevealStep(activeTreeQuery.data.root, reveal.path);
    if (step === "done") {
      revealSelectionRef.current = undefined;
      const container = folderTreeRef.current;
      const selectedRow = container?.querySelector<HTMLElement>(".folder-root .tree-row--active");
      if (container && selectedRow) {
        const viewport = container.getBoundingClientRect();
        const row = selectedRow.getBoundingClientRect();
        const top = viewport.top + container.clientTop;
        const bottom = top + container.clientHeight;
        if (row.top < top) {
          container.scrollTop += row.top - top;
        } else if (row.bottom > bottom) {
          container.scrollTop += row.bottom - bottom;
        }
      }
    } else if (step !== "waiting" && !reveal.requested.has(step.expand)) {
      reveal.requested.add(step.expand);
      changeDirectoryExpansion(activeSession, step.expand, true);
    }
  }, [searchActive, activeSession, currentPath, activeTreeQuery?.isFetched,
    activeTreeQuery?.data, changeDirectoryExpansion, revealNonce, peopleMode, peopleFoldersOpen]);

  useEffect(() => {
    if (tagsMode || !activeSession || !activeTreeQuery?.isFetched) return;
    if (initializedTreeSessionsRef.current.has(activeSession.id)) return;
    if (activeTreeQuery.data?.root.expanded) {
      initializedTreeSessionsRef.current.add(activeSession.id);
      return;
    }
    // Auto-expansion issues a second enumeration of the root for subfolders.
    // Let the grid paint first. Explicit actions above can still take precedence.
    if (rootPageLoading) return;
    let frame = requestAnimationFrame(() => {
      frame = requestAnimationFrame(() => {
        if (!initializedTreeSessionsRef.current.has(activeSession.id)) {
          changeDirectoryExpansion(activeSession, activeSession.rootPath, true);
        }
      });
    });
    return () => cancelAnimationFrame(frame);
  }, [
    activeSession,
    activeTreeQuery?.data?.root.expanded,
    activeTreeQuery?.isFetched,
    changeDirectoryExpansion,
    rootPageLoading,
    tagsMode,
  ]);

  useEffect(() => {
    const timeout = window.setTimeout(() => setDebouncedSearch(search), 180);
    return () => window.clearTimeout(timeout);
  }, [search]);

  useEffect(() => {
    if (searchOpen) searchInputRef.current?.focus();
  }, [searchOpen]);

  const showFolderContextMenu = useCallback((
    event: React.MouseEvent,
    session: FolderSession,
    entry: DirectorySummary,
  ) => {
    event.preventDefault();
    event.stopPropagation();
    setSortMenuOpen(false);
    setContextMenu({
      session,
      entry,
      x: event.clientX,
      y: event.clientY,
    });
  }, []);

  useEffect(() => {
    if (!contextMenu) return;
    const dismiss = () => setContextMenu(undefined);
    const dismissOnEscape = (event: KeyboardEvent) => {
      if (event.key === "Escape") dismiss();
    };
    window.addEventListener("pointerdown", dismiss);
    window.addEventListener("blur", dismiss);
    window.addEventListener("resize", dismiss);
    window.addEventListener("keydown", dismissOnEscape);
    document.addEventListener("scroll", dismiss, true);
    return () => {
      window.removeEventListener("pointerdown", dismiss);
      window.removeEventListener("blur", dismiss);
      window.removeEventListener("resize", dismiss);
      window.removeEventListener("keydown", dismissOnEscape);
      document.removeEventListener("scroll", dismiss, true);
    };
  }, [contextMenu]);

  const closeSearch = () => {
    setSearchOpen(false);
    setSearch("");
    setDebouncedSearch("");
  };
  const handleFolderSearchKey = (event: React.KeyboardEvent) => {
    if (!searchOpen || event.defaultPrevented || event.nativeEvent.isComposing || event.keyCode === 229) return;
    if (event.key === "Escape" && !contextMenu && !sortMenuOpen) {
      event.preventDefault();
      event.stopPropagation();
      closeSearch();
    } else if (event.key === "Enter" && event.target === searchInputRef.current) {
      event.preventDefault();
      event.stopPropagation();
      // Follow the displayed order after sorting and collapsing branches.
      folderTreeRef.current?.querySelector<HTMLButtonElement>(".tree-row--match .tree-row__main")?.click();
    }
  };
  const revealCurrentFolder = () => {
    if (!activeSession || !currentPath) return;
    if (searchOpen) closeSearch();
    revealSelectionRef.current = {
      sessionId: activeSession.id,
      path: currentPath,
      requested: new Set(),
    };
    setRevealNonce((nonce) => nonce + 1);
  };
  const collapseAllFolders = () => {
    revealSelectionRef.current = undefined;
    if (activeSession) initializedTreeSessionsRef.current.add(activeSession.id);
    for (const session of sessions) {
      void queryClient.cancelQueries({ queryKey: ["directory-tree", session.id] })
        .then(() => collapseDirectoryTree(session.id))
        .then(syncDirectoryTree)
        .catch(() => queryClient.invalidateQueries({ queryKey: ["directory-tree", session.id] }));
    }
  };
  const searchLoading = waitingForDebounce || searchQueries.some((query) => query.isLoading);
  const indexing = searchQueries.some((query) => !query.isError && query.data?.status === "indexing");
  const noMatches = searchQueries.every((query) => query.data?.status === "complete"
    && !query.isError && !query.data.matches.length);
  const displayedSessions = useMemo(() => {
    if (!dragOrder) return sessions;
    const sessionsByPath = new Map(sessions.map((session) => [session.rootPath, session]));
    return dragOrder.flatMap((path) => {
      const session = sessionsByPath.get(path);
      return session ? [session] : [];
    });
  }, [dragOrder, sessions]);

  const clearFolderDrag = useCallback(() => {
    draggedRootRef.current = undefined;
    dragOrderRef.current = undefined;
    dragPointerIdRef.current = undefined;
    setDraggedRoot(undefined);
    setDropTargetRoot(undefined);
    setDropPlacement(undefined);
    setDragOrder(undefined);
    setDragPreview(undefined);
  }, []);

  useEffect(() => {
    if (!draggedRoot) return;
    document.body.classList.add("is-folder-dragging");

    const moveFolder = (event: PointerEvent) => {
      if (event.pointerId !== dragPointerIdRef.current) return;
      event.preventDefault();
      setDragPreview((preview) => preview
        ? { ...preview, top: event.clientY - preview.pointerOffsetY }
        : preview);

      const target = document
        .elementFromPoint(event.clientX, event.clientY)
        ?.closest<HTMLElement>(".folder-root");
      const targetPath = target?.dataset.rootPath;
      if (!targetPath || targetPath === draggedRoot) {
        setDropTargetRoot(undefined);
        setDropPlacement(undefined);
        return;
      }

      const row = target.querySelector<HTMLElement>(":scope > .directory-node > .tree-row");
      if (!row) return;
      const bounds = row.getBoundingClientRect();
      const placement = event.clientY < bounds.top + bounds.height / 2 ? "before" : "after";
      const currentOrder = dragOrderRef.current ?? sessions.map((item) => item.rootPath);
      const nextOrder = moveFolderRelative(currentOrder, draggedRoot, targetPath, placement);
      if (nextOrder !== currentOrder) {
        dragOrderRef.current = nextOrder;
        setDragOrder(nextOrder);
      }
      setDropTargetRoot(targetPath);
      setDropPlacement(placement);
    };

    const finishFolderDrag = (event: PointerEvent) => {
      if (event.pointerId !== dragPointerIdRef.current) return;
      const reordered = dragOrderRef.current;
      if (reordered?.some((path, index) => path !== sessions[index]?.rootPath)) {
        onReorderFolders(reordered);
      }
      clearFolderDrag();
    };

    window.addEventListener("pointermove", moveFolder, { passive: false });
    window.addEventListener("pointerup", finishFolderDrag);
    window.addEventListener("pointercancel", finishFolderDrag);
    return () => {
      document.body.classList.remove("is-folder-dragging");
      window.removeEventListener("pointermove", moveFolder);
      window.removeEventListener("pointerup", finishFolderDrag);
      window.removeEventListener("pointercancel", finishFolderDrag);
    };
  }, [clearFolderDrag, draggedRoot, onReorderFolders, sessions]);

  const unavailable = folderRestoreStates.filter(state => state.status !== "ready");
  const folderRows: (FolderSession | FolderRestoreState)[] = displayedSessions.filter(session =>
    !unavailable.some(state => state.rootPath === session.rootPath));
  for (const state of unavailable) {
    const rank = folderRestoreStates.findIndex(item => item.rootPath === state.rootPath);
    const next = folderRows.findIndex(item => {
      const position = folderRestoreStates.findIndex(candidate => candidate.rootPath === item.rootPath);
      return position < 0 || position > rank;
    });
    folderRows.splice(next < 0 ? folderRows.length : next, 0, state);
  }


  return (
    <aside ref={sidebarRef} className={`sidebar ${peopleMode ? "sidebar--people" : ""}`} style={{ "--person-folder-share": `${personFolderShare}%` } as React.CSSProperties}>
      <div className="person-sidebar-tabs" role="tablist" aria-label="Sidebar view">
        <button role="tab" aria-selected={mode === "browse"} onClick={() => onModeChange("browse")}>
          <Images size={15} />
          <span>{t("navBrowse")}</span>
          <span className="person-sidebar-tabs__count">{total.toLocaleString()}</span>
        </button>
        <button role="tab" aria-selected={tagsMode} onClick={() => onModeChange("tags")}>
          <Tags size={15} />
          <span>{t("navTags")}</span>
          {tagCount === undefined ? null : <span className="person-sidebar-tabs__count">{tagCount.toLocaleString()}</span>}
        </button>
        {peopleModuleVisible ? <button role="tab" aria-selected={peopleMode} onClick={() => onModeChange("people")}>
          <Users size={15} />
          <span>{t("navPeople")}</span>
          <span className="person-sidebar-tabs__count">{(globalPeopleCount ?? 0).toLocaleString()}</span>
        </button> : null}
      </div>
      <div className="sidebar__tag-panel" hidden={!tagsMode}>{tagPanel}</div>
      {peopleMode ? globalPeoplePanel : null}

      {peopleMode && peopleFoldersOpen ? <div
        className="person-folder-resizer"
        role="separator"
        tabIndex={0}
        aria-label="调整人物与文件夹区域高度"
        aria-orientation="horizontal"
        aria-valuemin={15}
        aria-valuemax={75}
        aria-valuenow={Math.round(personFolderShare)}
        onPointerDown={(event) => {
          if (event.button !== 0) return;
          folderResizeRef.current = { pointerId: event.pointerId, startY: event.clientY, startShare: personFolderShare };
          event.currentTarget.setPointerCapture(event.pointerId);
          event.preventDefault();
        }}
        onPointerMove={(event) => {
          const drag = folderResizeRef.current;
          const height = sidebarRef.current?.clientHeight;
          if (!drag || drag.pointerId !== event.pointerId || !height) return;
          setPersonFolderShare(Math.round(Math.max(15, Math.min(75, drag.startShare + (drag.startY - event.clientY) * 100 / height))));
        }}
        onPointerUp={(event) => {
          if (folderResizeRef.current?.pointerId !== event.pointerId) return;
          folderResizeRef.current = null;
          window.localStorage.setItem("oxyviewer.personFolderShare", String(personFolderShare));
        }}
        onPointerCancel={() => { folderResizeRef.current = null; }}
        onLostPointerCapture={() => { folderResizeRef.current = null; }}
        onKeyDown={(event) => {
          const delta = event.key === "ArrowUp" ? 2 : event.key === "ArrowDown" ? -2 : 0;
          if (!delta) return;
          event.preventDefault();
          setPersonFolderShare((share) => {
            const next = Math.max(15, Math.min(75, share + delta));
            window.localStorage.setItem("oxyviewer.personFolderShare", String(next));
            return next;
          });
        }}
      /> : null}

      <div hidden={tagsMode} className={`sidebar__section sidebar__folders ${peopleMode && !peopleFoldersOpen ? "person-folders-collapsed" : ""}`}
        onKeyDown={handleFolderSearchKey}>
        <div className="sidebar__heading">
          {peopleMode ? <button className="person-folder-toggle" onClick={() => setPeopleFoldersOpen((value) => !value)}>{peopleFoldersOpen ? "▾" : "▸"} {t("folders")} · {currentPath?.split(/[\\/]/).at(-1) ?? "—"}</button> : <span>{t("folders")}</span>}
          <div className="sidebar__heading-actions">
            <button
              className={searchOpen ? "is-active" : undefined}
              title={t("searchFolders")}
              aria-label={t("searchFolders")}
              disabled={sessions.length === 0}
              onClick={() => searchOpen ? closeSearch() : setSearchOpen(true)}
            >
              <Search size={13} />
            </button>
            <button
              title={t("revealCurrentFolder")}
              aria-label={t("revealCurrentFolder")}
              disabled={!activeSession || !currentPath}
              onClick={revealCurrentFolder}
            >
              <Crosshair size={13} />
            </button>
            <button
              title={t("collapseAllFolders")}
              aria-label={t("collapseAllFolders")}
              disabled={sessions.length === 0}
              onClick={collapseAllFolders}
            >
              <ListCollapse size={13} />
            </button>
            <button
              title={t("refreshFolder")}
              aria-label={t("refreshFolder")}
              disabled={isRefreshing || (sessions.length === 0 && folderRestoreStates.length === 0)}
              onClick={onRefresh}
            >
              <RefreshCw className={isRefreshing ? "tree-row__loader" : undefined} size={13} />
            </button>
            <button className="sidebar__add-folder" data-guide-anchor="folder" title={t("openFolder")} onClick={onOpen}>
              <Plus size={14} />
            </button>
            <FolderSettingsMenu open={sortMenuOpen} onOpenChange={setSortMenuOpen}
              disabled={sessions.length === 0} folderSort={folderSort}
              onFolderSortChange={onFolderSortChange} folderDragEnabled={folderDragEnabled}
              onFolderDragEnabledChange={onFolderDragEnabledChange} t={t} />
          </div>
        </div>

        {searchOpen ? (
          <label className="folder-search">
            <Search size={13} />
            <input
              ref={searchInputRef}
              value={search}
              onChange={(event) => setSearch(event.target.value)}
              placeholder={t("searchFolderNames")}
              aria-label={t("searchFolderNames")}
            />
            <button onClick={closeSearch} title={t("closeFolderSearch")}>
              <X size={12} />
            </button>
          </label>
        ) : null}

        <div ref={folderTreeRef} className="sidebar__section--folders">
          {searchActive ? folderRestoreStates.filter(state => state.status !== "ready").map(state =>
            <UnavailableFolder key={state.rootPath} path={state.rootPath} error={state.error} restoring={state.status === "restoring" || state.checking}
              onRetry={onRetryRoot} onRemove={onRemoveRoot} onRelocate={onRelocateRoot} t={t} />) : null}
          {searchActive ? (
            <div className="folder-search__results" aria-live="polite">
              {searchQueries.map((query, index) => {
                const session = sessions[index];
                return <FolderSearchRoot key={session.id} session={session} query={query}
                  currentPath={activeSession?.id === session.id ? currentPath : undefined}
                  search={normalizedSearch} onNavigate={onNavigate} onContextMenu={showFolderContextMenu}
                  onRetrySearch={onRetrySearch} t={t} />;
              })}
              {searchLoading ? (
                <div className="folder-search__state"><LoaderCircle className="search-spinner" size={14} aria-hidden="true" />{t("searchingFolders")}</div>
              ) : indexing ? (
                <div className="folder-search__state"><LoaderCircle className="search-spinner" size={14} aria-hidden="true" />{t("folderIndexing")}</div>
              ) : noMatches ? (
                <div className="folder-search__state">{t("noMatchingFolders")}</div>
              ) : null}
            </div>
          ) : folderRows.map((session) => {
            if ("status" in session) return <UnavailableFolder key={session.rootPath} path={session.rootPath} error={session.error} restoring={session.status === "restoring" || session.checking}
              onRetry={onRetryRoot} onRemove={onRemoveRoot} onRelocate={onRelocateRoot} t={t} />;
            const sessionIndex = sessions.findIndex((item) => item.id === session.id);
            const tree = directoryTreeQueries[sessionIndex]?.data ?? directoryTreePlaceholder(session);
            return (
              <div
                key={session.rootPath}
                data-root-path={session.rootPath}
                className={`folder-root ${draggedRoot === session.rootPath ? "is-dragging" : ""} ${dropTargetRoot === session.rootPath && dropPlacement ? `is-drop-${dropPlacement}` : ""}`}
              >
                <DirectoryNode
                  session={session}
                  node={tree.root}
                  currentPath={activeSession?.rootPath === session.rootPath ? currentPath : undefined}
                  depth={0}
                  onNavigate={onNavigate}
                  onExpandedChange={changeDirectoryExpansion}
                  onContextMenu={showFolderContextMenu}
                  onRemove={onRemove}
                  removeLabel={t("removeFolder")}
                  dragLabel={t("dragFolderToReorder")}
                  rootDraggable={folderDragEnabled && folderSort === "import"}
                  onRootPointerDown={(event) => {
                  if (event.button !== 0 || !event.isPrimary) return;
                  event.preventDefault();
                  const initialOrder = sessions.map((item) => item.rootPath);
                  const row = event.currentTarget.closest<HTMLElement>(".tree-row");
                  if (!row) return;
                  const bounds = row.getBoundingClientRect();
                  draggedRootRef.current = session.rootPath;
                  dragOrderRef.current = initialOrder;
                  dragPointerIdRef.current = event.pointerId;
                  setDraggedRoot(session.rootPath);
                  setDragOrder(initialOrder);
                  setDragPreview({
                    left: bounds.left,
                    top: bounds.top,
                    width: bounds.width,
                    height: bounds.height,
                    pointerOffsetY: event.clientY - bounds.top,
                    name: session.displayName,
                  });
                  }}
                />
              </div>
            );
          })}

          {dragPreview ? createPortal(
            <div
              className="folder-drag-preview"
              style={{
                left: dragPreview.left,
                top: dragPreview.top,
                width: dragPreview.width,
                height: dragPreview.height,
              }}
              aria-hidden="true"
            >
              <GripVertical size={13} />
              <span className="folder-drag-preview__toggle"><ChevronRight size={13} /></span>
              <Folder size={15} />
              <span>{dragPreview.name}</span>
            </div>,
            document.body,
          ) : null}

          {!tagsMode && contextMenu ? createPortal(
            <div
              ref={contextMenuRef}
              className="folder-context-menu"
              role="menu"
              aria-label={contextMenu.entry.name}
              style={{ left: contextMenu.x, top: contextMenu.y }}
              onContextMenu={(event) => event.preventDefault()}
              onPointerDown={(event) => event.stopPropagation()}
            >
              <button
                autoFocus
                role="menuitem"
                onClick={() => {
                  const { session, entry } = contextMenu;
                  setContextMenu(undefined);
                  onCopyFolderPath(session, entry.path, true);
                }}
              >
                <Copy size={13} />
                {t("copyRelativePath")}
              </button>
              <button
                role="menuitem"
                onClick={() => {
                  const { session, entry } = contextMenu;
                  setContextMenu(undefined);
                  onCopyFolderPath(session, entry.path, false);
                }}
              >
                <Copy size={13} />
                {t("copyAbsolutePath")}
              </button>
              <button
                role="menuitem"
                onClick={() => {
                  const { entry } = contextMenu;
                  setContextMenu(undefined);
                  onOpenInFileManager(entry.path);
                }}
              >
                <FolderOpen size={13} />
                {t(FILE_MANAGER_LABEL[platformFileManager()])}
              </button>
              <div role="separator" />
              <button
                role="menuitem"
                onClick={() => {
                  const { session, entry } = contextMenu;
                  setContextMenu(undefined);
                  void metadataSync.start(session, entry.path);
                }}
              >
                <FileInput size={13} />
                {t("folderMetadataSync")}
              </button>
              {onMigrateFolder ? <button
                role="menuitem"
                disabled={migrationBusy}
                onClick={() => {
                  const { session, entry } = contextMenu;
                  setContextMenu(undefined);
                  onMigrateFolder(session, entry);
                }}
              >
                <FolderInput size={13} />
                {t("folderMigration")}
              </button> : null}
              <div role="separator" />
              <button
                data-variant="danger"
                role="menuitem"
                onClick={() => {
                  const { session, entry } = contextMenu;
                  setContextMenu(undefined);
                  setPendingTrash({ session, entry });
                }}
              >
                <Trash2 size={13} />
                {t(contextMenu.session.deletionMode === "permanent" ? "deletePermanently" : "trashFolder")}
              </button>
            </div>,
            document.body,
          ) : null}

          {metadataSync.state ? <FolderMetadataSyncDialog
            state={metadataSync.state}
            onSetup={source => void metadataSync.setup(source)}
            onCancel={metadataSync.cancel}
            onClose={metadataSync.close}
            t={t}
          /> : null}

          {pendingTrash ? (
            <ConfirmTrashDialog
              deletionMode={pendingTrash.session.deletionMode}
              itemName={pendingTrash.entry.name}
              onCancel={() => setPendingTrash(undefined)}
              onConfirm={() => {
                const { session, entry } = pendingTrash;
                setPendingTrash(undefined);
                onTrashFolder(session, entry.path);
              }}
              t={t}
            />
          ) : null}

          {sessions.length === 0 ? (
            <button className="sidebar__folder-prompt" onClick={onOpen}>
              <Plus size={15} />
              <span>{t("chooseFolderHere")}</span>
            </button>
          ) : null}

        </div>

      </div>

      <div className="sidebar__bottom">
        <button
          className="sidebar__bottom-btn"
          title={settingsLabel}
          aria-label={settingsLabel}
          onClick={onSettings}
        >
          <Settings size={15} />
          {availableUpdate ? <span className="sidebar__update-dot" aria-hidden="true" /> : null}
        </button>
      </div>
    </aside>
  );
}
