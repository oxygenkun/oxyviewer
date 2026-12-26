import { Select } from "../ui/Select";
import { useEffect, useState, type ReactNode } from "react";
import {
  ArrowDownAZ,
  ArrowDownZA,
  ArrowDown,
  ArrowUp,
  Grid3x2,
  Film,
  PanelLeftClose,
  PanelLeftOpen,
  PanelRightClose,
  PanelRightOpen,
  Search,
  SlidersHorizontal,
  Tag,
  Tags,
  TagX,
} from "lucide-react";
import type { MessageKey } from "@/lib/i18n";
import { runWorkspaceCommand } from "@/lib/ui/viewerCommands";
import { useWorkspaceStore } from "@/store";
import type { AssetSort, SortDirection, TagPresence, ViewMode } from "@/types";
import { WorkspaceSearch } from "./WorkspaceSearch";
import { MetadataFilterBar } from "./MetadataFilterBar";

const views: Array<[ViewMode, typeof Grid3x2, MessageKey]> = [
  ["grid", Grid3x2, "viewGrid"],
  ["loupe", Search, "viewLoupe"],
];

const tagModes = {
  all: { icon: Tag, label: "tagPresenceAll", next: "tagged" },
  tagged: { icon: Tags, label: "tagPresenceTagged", next: "untagged" },
  untagged: { icon: TagX, label: "tagPresenceUntagged", next: "all" },
} satisfies Record<TagPresence, { icon: typeof Tag; label: MessageKey; next: TagPresence }>;

interface ToolbarProps {
  videosOnly?: boolean;
  onToggleVideos?: () => void;
  onOpenVideo?: () => void;
  total: number;
  loading?: boolean;
  t: (key: MessageKey) => string;
}

export function Toolbar({ total, loading, t, onOpenVideo, videosOnly, onToggleVideos }: ToolbarProps) {
  const {
    sort, setSort, direction, toggleDirection, tagPresence, minimumRating, colorLabels, pickLabels,
  } = useWorkspaceStore();

  const { icon: TagIcon, label, next } = tagModes[tagPresence];
  const [announcedTotal, setAnnouncedTotal] = useState(loading ? undefined : total);
  useEffect(() => {
    if (loading) return;
    const timer = window.setTimeout(() => setAnnouncedTotal(total), 250);
    return () => window.clearTimeout(timer);
  }, [total, loading]);

  return (
    <>
      <WorkspaceHeader onOpenVideo={onOpenVideo} search={<WorkspaceSearch t={t} />} t={t} />
      <span className="search-result-announcement" aria-live="polite" aria-atomic="true">
        {announcedTotal === undefined ? null : `${announcedTotal.toLocaleString()} ${t(videosOnly ? "videoFiles" : "mediaFiles")}`}
      </span>
      <MetadataFilterBar
        beforeRating={
          <button className="icon-button tag-presence-filter" title={t(label)} aria-label={t(label)}
            aria-pressed={tagPresence !== "all"} onClick={() => useWorkspaceStore.setState({ tagPresence: next })}>
            <TagIcon size={15} />
          </button>
        }
        filters={{ minimumRating: minimumRating ?? null, colorLabels, pickLabels }}
        onChange={(filters) => useWorkspaceStore.setState({
          ...filters, minimumRating: filters.minimumRating ?? undefined,
        })}
        t={t}
      >
        {onToggleVideos && <button className="icon-button video-filter" title={t("videosOnly")} aria-label={t("videosOnly")}
          aria-pressed={!!videosOnly} onClick={onToggleVideos}><Film size={14} /></button>}
        <AssetSortControls sort={sort} direction={direction} onSort={setSort} onToggleDirection={toggleDirection} t={t} />
      </MetadataFilterBar>
    </>
  );
}
export function WorkspaceHeader({ search, loupeDisabled, t, onOpenVideo }: {
  onOpenVideo?: () => void;
  search: ReactNode;
  loupeDisabled?: boolean;
  t: ToolbarProps["t"];
}) {
  const { view, setView, inspectorOpen, leftPanelOpen } = useWorkspaceStore();
  return (
    <header className="toolbar">
      <button className="icon-button" data-guide-anchor="sidebar" title={t("collapse")} aria-pressed={leftPanelOpen} onClick={() => runWorkspaceCommand("ui.toggleSidebar")}>
        {leftPanelOpen ? <PanelLeftClose size={16} /> : <PanelLeftOpen size={16} />}
      </button>
      {search}
      <div className="toolbar__actions">
        {onOpenVideo && <button className="icon-button toolbar__video" onClick={onOpenVideo} title={t("openVideo")} aria-label={t("openVideo")}><Film size={16} /></button>}
        <div className="segmented" aria-label={t("viewMode")}>
          {views.map(([mode, Icon, label]) => (
            <button
              key={mode}
              data-guide-anchor={mode}
              className={view === mode ? "is-active" : ""}
              onClick={() => setView(mode)}
              title={t(label)}
              aria-label={t(label)}
              aria-pressed={view === mode}
              disabled={mode === "loupe" && loupeDisabled}
            >
              <Icon size={15} />
            </button>
          ))}
        </div>
        <button className="icon-button" data-guide-anchor="inspector-toggle" onClick={() => runWorkspaceCommand("ui.toggleInspector")} aria-pressed={inspectorOpen} title={t("inspector")}>
          {inspectorOpen ? <PanelRightClose size={16} /> : <PanelRightOpen size={16} />}
        </button>
      </div>
    </header>
  );
}

export function AssetSortControls({ sort, direction, onSort, onToggleDirection, t }: {
  sort: AssetSort;
  direction: SortDirection;
  onSort: (sort: AssetSort) => void;
  onToggleDirection: () => void;
  t: ToolbarProps["t"];
}) {
  const ascending = direction === "ascending";
  const Icon = sort === "name"
    ? (ascending ? ArrowDownAZ : ArrowDownZA)
    : (ascending ? ArrowUp : ArrowDown);
  const label = t(ascending ? "sortAscending" : "sortDescending");
  return (
    <div className="filterbar__sort">
      <SlidersHorizontal size={14} />
      <Select label={t("folderSort")} size="small" value={sort} onValueChange={onSort}
        options={[
          { value: "name", label: t("sortName") },
          { value: "modified", label: t("sortModified") },
          { value: "size", label: t("sortSize") },
        ]} />
      <button type="button" onClick={onToggleDirection} title={label} aria-label={label}>
        <Icon size={15} />
      </button>
    </div>
  );
}
