import { useQuery } from "@tanstack/react-query";
import { CircleAlert, Folder, FolderTree, HardDrive, LoaderCircle } from "lucide-react";
import { useEffect, useLayoutEffect, useMemo, useState, type ReactNode } from "react";
import { listCustomTags } from "@/lib/api";
import { splitTagInput } from "@/lib/assets/tagSearch";
import type { MessageKey } from "@/lib/i18n";
import { useWorkspaceStore } from "@/store";
import type { AssetSearchScope, TagMatchMode } from "@/types";
import { Button } from "../ui/Button";
import { SearchField } from "./SearchField";

type Translate = (key: MessageKey) => string;
type TagId = number | string;
const scopes = {
  folder: { label: "searchFolderOnly", icon: Folder },
  subtree: { label: "searchSubtree", icon: FolderTree },
  root: { label: "searchRoot", icon: HardDrive },
} as const;

interface TagSearchFieldProps<Id extends TagId> {
  search: string;
  reset?: number;
  selected: Id[];
  match: TagMatchMode;
  options?: readonly { id: Id; path: string }[];
  onSearch: (search: string) => void;
  onCommit?: () => void;
  onSelect: (tags: Id[]) => void;
  onMatch: (match: TagMatchMode) => void;
  onClear: () => void;
  error?: ReactNode;
  scope?: AssetSearchScope;
  onScope?: (scope: AssetSearchScope) => void;
  t: Translate;
}

export function WorkspaceSearch({ t }: { t: Translate }) {
  const { searchScope, sidebarMode, search, setSearch, tagIds, setTagIds, tagMatch, setTagMatch, clearSearch, searchReset } = useWorkspaceStore();
  // Only cross-directory searches scan an entire root. Keep the loaded
  // folder immediate, and coalesce remote work without delaying # completion.
  const batchEdits = sidebarMode === "browse" && searchScope !== "folder";
  const [edit, setEdit] = useState<{ value: string; base: string; reset: number }>();
  const pending = batchEdits && edit && edit.base === search && edit.reset === searchReset ? edit : undefined;
  if (edit && !pending) setEdit(undefined);
  const commit = () => {
    if (pending) setSearch(pending.value);
  };
  useLayoutEffect(() => {
    if (!pending) return;
    const timer = window.setTimeout(() => setSearch(pending.value), 150);
    return () => window.clearTimeout(timer);
  }, [pending, setSearch]);

  const editFilename = (value: string) => {
    if (value === (pending?.value ?? search)) return;
    if (!batchEdits || !value.trim() || value === search) {
      setEdit(undefined);
      if (value !== search) setSearch(value);
    } else {
      setEdit({ value, base: search, reset: searchReset });
    }
  };
  const tags = useQuery({ queryKey: ["custom-tags"], queryFn: listCustomTags });
  useEffect(() => {
    if (!tags.isSuccess || !tags.data) return;
    const available = new Set(tags.data.map((tag) => tag.id));
    const valid = tagIds.filter((id) => available.has(id));
    if (valid.length !== tagIds.length) setTagIds(valid);
  }, [tags.data, tags.isSuccess, tagIds, setTagIds]);

  return <TagSearchField search={pending?.value ?? search} reset={searchReset} selected={tagIds} match={tagMatch}
    options={tags.data} onSearch={editFilename} onCommit={commit}
    onSelect={(ids) => { commit(); setTagIds(ids); }}
    onMatch={(mode) => { commit(); setTagMatch(mode); }}
    onClear={clearSearch} t={t}
    scope={sidebarMode === "browse" ? searchScope : undefined}
    onScope={(scope) => { commit(); useWorkspaceStore.setState({ searchScope: scope }); }}
    error={tags.isError ? <div role="status">{t("searchTagsUnavailable")}
      <Button size="small" onClick={() => void tags.refetch()}>{t("retry")}</Button></div> : undefined} />;
}

export function TagSearchField<Id extends TagId>({
  search, reset, selected, match, options, onSearch, onCommit, onSelect, onMatch, onClear, error, scope, onScope, t,
}: TagSearchFieldProps<Id>) {
  const [draft, setDraft] = useState({ text: search, search, reset });
  const [recent, setRecent] = useState<Id[]>([]);
  if (draft.search !== search || draft.reset !== reset) setDraft({ text: search, search, reset });

  const { text } = draft;
  const input = splitTagInput(text);
  const tagsById = useMemo(() => new Map(options?.map((tag) => [tag.id, tag])), [options]);
  const suggestions = useMemo(() => {
    if (input.needle !== undefined) {
      const needle = input.needle.trim().toLocaleLowerCase();
      return (options ?? []).filter((tag) => !selected.includes(tag.id)
        && (tag.path.replaceAll("|", " › ").toLocaleLowerCase().includes(needle)
          || tag.path.toLocaleLowerCase().includes(needle)));
    }
    return text ? [] : recent.flatMap((id) => selected.includes(id) ? [] : tagsById.get(id) ?? []);
  }, [options, selected, input.needle, text, recent, tagsById]);
  const pathFor = (id: Id) => (tagsById.get(id)?.path ?? `#${id}`).replaceAll("|", " › ");

  const activeScope = scope && scope !== "folder" ? scopes[scope] : undefined;
  return <SearchField value={text} label={t("searchFilenameTags")} clearLabel={t("clearSearchTags")}
    onCommit={onCommit}
    context={activeScope && { label: t(activeScope.label), icon: <activeScope.icon size={13} aria-hidden="true" /> }}
    onChange={(value) => {
      const filename = splitTagInput(value).filename;
      setDraft({ text: value, search: filename, reset });
      onSearch(filename);
    }}
    tokensLabel={t("selectedSearchTags")}
    tokens={selected.map((id) => ({ id: String(id), label: pathFor(id), removeLabel: `${t("removeSearchTag")}: ${pathFor(id)}` }))}
    onRemoveToken={(id) => onSelect(selected.filter((value) => String(value) !== id))}
    onClear={() => { setDraft({ text: "", search: "", reset }); onClear(); }}
    suggestions={suggestions.map((tag) => ({ id: String(tag.id), label: pathFor(tag.id) }))}
    suggestionsLabel={input.needle === undefined ? t("recentSearchTags") : t("matchingSearchTags")}
    onSelectSuggestion={(value) => {
      const tag = suggestions.find(({ id }) => String(id) === value);
      if (!tag) return;
      onSelect([...selected, tag.id]);
      setRecent((previous) => [tag.id, ...previous.filter((id) => id !== tag.id)].slice(0, 6));
      setDraft({ text: input.filename, search, reset });
    }}
    panelContent={<>
      {scope && <div className="search-field__mode" role="group" aria-label={t("searchScope")}>
        {(["folder", "subtree", "root"] as const).map((value) => {
          const { label, icon: Icon } = scopes[value];
          return <Button key={value} size="small" variant="ghost" aria-pressed={scope === value}
            onMouseDown={(event) => event.preventDefault()} onClick={() => onScope?.(value)}>
            <Icon size={14} aria-hidden="true" />{t(label)}
          </Button>;
        })}
      </div>}
      {selected.length ? <div className="search-field__mode" role="group" aria-label={t("searchTagMode")}>
        {(["all", "any"] as const).map((mode) => <Button key={mode} size="small" variant="ghost"
          aria-pressed={match === mode} onMouseDown={(event) => event.preventDefault()} onClick={() => onMatch(mode)}>
          {t(mode === "all" ? "searchTagsAll" : "searchTagsAny")}
        </Button>)}
      </div> : null}
    </>}
    emptyMessage={error ?? (options === undefined ? t("loading")
      : input.needle !== undefined ? t("noMatchingSearchTags")
      : scope && text ? null : t("searchTagHint"))}
  />;
}

export function SearchFeedback({ message, empty, onRetry, retrying, t }: {
  message: string;
  empty: boolean;
  onRetry?: () => void;
  retrying?: boolean;
  t: Translate;
}) {
  const Icon = onRetry ? CircleAlert : LoaderCircle;
  return <div className={empty ? "workspace-empty search-feedback" : "search-feedback search-feedback--row"} role="status">
    <Icon className={onRetry ? "search-warning" : "search-spinner"} size={empty ? 26 : 14} aria-hidden="true" />
    <span title={message}>{message}</span>
    {onRetry && <Button size="small" onClick={onRetry} loading={retrying}>{t("retry")}</Button>}
  </div>;
}
