import { useQueryClient } from "@tanstack/react-query";
import { ChevronDown, ChevronRight, Pause, Play, ScanLine, Tag, Tags } from "lucide-react";
import { useDeferredValue, useMemo, useState, type CSSProperties } from "react";
import { Button } from "@/components/ui/Button";
import { MetadataFilterBar } from "./MetadataFilterBar";
import { AssetSortControls, WorkspaceHeader } from "./Toolbar";
import { TagSearchField } from "./WorkspaceSearch";
import { cancelTagScan, setTagScanPaused, startTagScan } from "@/lib/api";
import { tagBreadcrumbs, type TagBrowseView } from "@/lib/hooks/useTagBrowse";
import type { MessageKey } from "@/lib/i18n";

type Translate = (key: MessageKey) => string;

export function TagBrowseSidebar({ browse, t }: { browse: TagBrowseView; t: Translate }) {
  const [search, setSearch] = useState("");
  const [expanded, setExpanded] = useState<Set<string>>(() => new Set());
  const needle = useDeferredValue(search.trim().toLowerCase().replace(/\s*[›|]\s*/g, "|"));
  const nodes = browse.tree?.nodes;
  const rows = useMemo(() => {
    if (!nodes) return [];
    const children = new Map<string | null, typeof nodes>();
    const byKey = new Map(nodes.map((node) => [node.key, node]));
    const visible = new Set<string>();
    for (const node of nodes) {
      const siblings = children.get(node.parentKey) ?? [];
      siblings.push(node);
      children.set(node.parentKey, siblings);
      if (needle && (node.path.toLowerCase().includes(needle) || node.name.toLowerCase().includes(needle))) {
        let current: typeof node | undefined = node;
        while (current && !visible.has(current.key)) {
          visible.add(current.key);
          current = current.parentKey ? byKey.get(current.parentKey) : undefined;
        }
      }
    }
    const result: { node: (typeof nodes)[number]; depth: number; children: boolean; open: boolean }[] = [];
    const visit = (parent: string | null, depth: number) => {
      const siblings = children.get(parent) ?? [];
      siblings.sort((a, b) => a.name.localeCompare(b.name, undefined, { numeric: true }));
      for (const node of siblings) {
        if (needle && !visible.has(node.key)) continue;
        const branch = (children.get(node.key) ?? []).some((child) => !needle || visible.has(child.key));
        const open = Boolean(needle) || expanded.has(node.key);
        result.push({ node, depth, children: branch, open });
        if (open) visit(node.key, depth + 1);
      }
    };
    visit(null, 0);
    return result;
  }, [expanded, needle, nodes]);

  return (
    <section className="tag-sidebar" aria-label={t("navTags")}>
      <input type="search" value={search} onChange={(event) => setSearch(event.currentTarget.value)}
        className="tag-sidebar__search" placeholder={t("searchTagTree")} aria-label={t("searchTagTree")} />
      <div className="tag-sidebar__rows">
        <div className={`tree-row ${browse.tagKey === null ? "tree-row--active" : ""}`}>
          <button className="tree-row__main tag-sidebar__all" onClick={() => browse.selectTag(null)} aria-pressed={browse.tagKey === null}>
            <Tags size={15} /><span>{t("allTags")}</span><small>{(browse.tree?.count ?? 0).toLocaleString()}</small>
          </button>
        </div>
        {rows.map(({ node, depth, children, open }) => (
          <div key={node.key} className={`tree-row tree-row--directory ${browse.tagKey === node.key ? "tree-row--active" : ""}`}
            style={{ "--tree-indent": `${depth * 13}px` } as CSSProperties}>
            <button className="tree-row__toggle" disabled={!children || Boolean(needle)}
              aria-expanded={children ? open : undefined} aria-label={t(open ? "tagCollapse" : "tagExpand")}
              onClick={() => setExpanded((current) => {
                const next = new Set(current);
                if (open) next.delete(node.key); else next.add(node.key);
                return next;
              })}>{children ? (open ? <ChevronDown size={13} /> : <ChevronRight size={13} />) : null}</button>
            <button className="tree-row__main" onClick={() => browse.selectTag(node.key)}
              title={node.path.replaceAll("|", " › ")} aria-pressed={browse.tagKey === node.key}>
              <Tag size={14} /><span>{node.name}</span><small>{node.count.toLocaleString()}</small>
            </button>
          </div>
        ))}
        {needle && rows.length === 0 ? <div className="folder-search__state" role="status">{t("noMatchingTags")}</div> : null}
      </div>
      <TagScanControls browse={browse} t={t} />
    </section>
  );
}

export function TagWorkspaceToolbar({ browse, t }: { browse: TagBrowseView; t: Translate }) {
  const nodes = browse.tree?.nodes;
  const options = useMemo(() => nodes?.map(({ key, path }) => ({ id: key, path })), [nodes]);
  return <>
    <WorkspaceHeader t={t} loupeDisabled={!browse.assets.length && !browse.held} search={
      <TagSearchField search={browse.search} selected={browse.searchTags} match={browse.searchTagMatch}
        options={options} onSearch={browse.changeSearch} onSelect={browse.changeSearchTags}
        onMatch={browse.changeSearchTagMatch} onClear={browse.clearTagSearch} t={t} />
    } />
    <MetadataFilterBar filters={browse.filters} onChange={browse.changeFilters} t={t}>
      <AssetSortControls sort={browse.sort} direction={browse.direction} onSort={browse.setSort}
        onToggleDirection={browse.toggleDirection} t={t} />
    </MetadataFilterBar>
    <div className="tag-pathbar">
      <TagBrowseBreadcrumbs browse={browse} t={t} />
      <select className="tag-folder-layout" aria-label={t("tagFolderLayout")} value={browse.layout}
        onChange={(event) => browse.selectLayout(event.currentTarget.value === "tree" ? "tree" : "flat")}>
        <option value="flat">{t("tagFolderFlat")}</option>
        <option value="tree">{t("tagFolderTree")}</option>
      </select>
    </div>
  </>;
}

export function TagBrowseBreadcrumbs({ browse, t }: {
  browse: Pick<TagBrowseView, "root" | "directory" | "tag" | "tagKey" | "show">;
  t: Translate;
}) {
  const path = browse.root && browse.directory ? tagBreadcrumbs(browse.root, browse.directory) : [];
  const label = browse.tag?.path.replaceAll("|", " › ") ?? browse.tagKey?.replaceAll("|", " › ") ?? t("allTags");
  return (
    <nav className="tag-breadcrumbs" aria-label={t("tagBreadcrumbs")}>
      <button onClick={() => browse.show()} aria-current={!path.length ? "page" : undefined} title={label}>{label}</button>
      {path.map((crumb, index) => (
        <span key={crumb.path}>
          <ChevronRight size={11} aria-hidden="true" />
          <button title={crumb.path} onClick={() => browse.show(crumb)}
            aria-current={index === path.length - 1 ? "page" : undefined}>
            {crumb.path.split(/[\\/]/).filter(Boolean).at(-1) ?? crumb.path}
          </button>
        </span>
      ))}
    </nav>
  );
}

export function TagScanControls({ browse, t }: { browse: Pick<TagBrowseView, "scan" | "tree">; t: Translate }) {
  const [root, setRoot] = useState("");
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const client = useQueryClient();
  const status = browse.scan;
  const roots = browse.tree?.roots ?? [];
  const scope = roots.includes(root) ? root : "";
  const run = async (action: () => Promise<void>) => {
    setBusy(true);
    setError("");
    try {
      await action();
      await client.invalidateQueries({ queryKey: ["tag-scan-status"] });
    } catch (cause) {
      setError(String(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="tag-scan">
      {status?.running || status?.cancelled || status?.processed || status?.failed ? (
        <div className="tag-scan__progress" role="status" aria-live="polite">
          <span>{t(status.running
            ? status.paused ? "scanTagsPaused" : status.readingEmbedded ? "scanTagsEmbedded" : "scanTagsSidecars"
            : status.cancelled ? "scanTagsCancelled" : "scanTagsComplete")}</span>
          <span>{t("scanTagsProcessed").replace("{count}", status.processed.toLocaleString())}
            {status.failed > 0 ? ` · ${t("scanTagsFailed").replace("{count}", status.failed.toLocaleString())}` : null}
          </span>
        </div>
      ) : null}
      <div className="tag-scan__scope">
        <select aria-label={t("tagScanRoot")} value={scope} onChange={(event) => setRoot(event.currentTarget.value)}
          disabled={status?.running || !roots.length}>
          <option value="">{t("scanAllTagRoots")}</option>
          {roots.map((path) => <option value={path} key={path}>{path}</option>)}
        </select>
        {status?.running ? null : (
          <Button onClick={() => void run(() => startTagScan(scope || null))} disabled={busy || !roots.length}>
            <ScanLine size={14} /> {t("scanTags")}
          </Button>
        )}
      </div>
      {status?.running ? (
        <div className="tag-scan__actions">
          <Button onClick={() => void run(() => setTagScanPaused(!status.paused))} disabled={busy || status.cancelled}>
            {status.paused ? <Play size={14} /> : <Pause size={14} />}
            {t(status.paused ? "resumeTagScan" : "pauseTagScan")}
          </Button>
          <Button onClick={() => void run(cancelTagScan)} disabled={busy || status.cancelled}>{t("cancel")}</Button>
        </div>
      ) : null}
      {error ? <span role="alert">{error}</span> : null}
    </div>
  );
}
