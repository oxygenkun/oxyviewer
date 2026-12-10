import { useQuery } from "@tanstack/react-query";
import { useEffect, useMemo, useState, type ReactNode } from "react";
import { listCustomTags } from "@/lib/api";
import { splitTagInput } from "@/lib/assets/tagSearch";
import type { MessageKey } from "@/lib/i18n";
import { useWorkspaceStore } from "@/store";
import type { TagMatchMode } from "@/types";
import { SearchField } from "./SearchField";

type Translate = (key: MessageKey) => string;
type TagId = number | string;

interface TagSearchFieldProps<Id extends TagId> {
  search: string;
  reset?: number;
  selected: Id[];
  match: TagMatchMode;
  options?: readonly { id: Id; path: string }[];
  onSearch: (search: string) => void;
  onSelect: (tags: Id[]) => void;
  onMatch: (match: TagMatchMode) => void;
  onClear: () => void;
  error?: ReactNode;
  t: Translate;
}

export function WorkspaceSearch({ t }: { t: Translate }) {
  const { search, setSearch, tagIds, setTagIds, tagMatch, setTagMatch, clearSearch, searchReset } = useWorkspaceStore();
  const tags = useQuery({ queryKey: ["custom-tags"], queryFn: listCustomTags });
  useEffect(() => {
    if (!tags.isSuccess || !tags.data) return;
    const available = new Set(tags.data.map((tag) => tag.id));
    const valid = tagIds.filter((id) => available.has(id));
    if (valid.length !== tagIds.length) setTagIds(valid);
  }, [tags.data, tags.isSuccess, tagIds, setTagIds]);

  return <TagSearchField search={search} reset={searchReset} selected={tagIds} match={tagMatch}
    options={tags.data} onSearch={setSearch} onSelect={setTagIds} onMatch={setTagMatch}
    onClear={clearSearch} t={t}
    error={tags.isError ? <div role="status">{t("searchTagsUnavailable")}
      <button type="button" onClick={() => void tags.refetch()}>{t("retry")}</button></div> : undefined} />;
}

export function TagSearchField<Id extends TagId>({
  search, reset, selected, match, options, onSearch, onSelect, onMatch, onClear, error, t,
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

  return <SearchField value={text} label={t("searchFilenameTags")} clearLabel={t("clearSearchTags")}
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
    panelContent={selected.length ? <div className="search-field__mode" role="group" aria-label={t("searchTagMode")}>
      {(["all", "any"] as const).map((mode) => <button key={mode} type="button"
        aria-pressed={match === mode} onClick={() => onMatch(mode)}>
        {t(mode === "all" ? "searchTagsAll" : "searchTagsAny")}
      </button>)}
    </div> : null}
    emptyMessage={error ?? (options === undefined ? t("loading") : input.needle !== undefined ? t("noMatchingSearchTags") : t("searchTagHint"))}
  />;
}
