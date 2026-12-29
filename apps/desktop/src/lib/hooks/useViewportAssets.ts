import { useCallback, useEffect, useMemo, useState } from "react";
import { listAssets } from "@/lib/api";
import { useWorkspaceStore } from "@/store";
import type { AssetQuery, AssetSummary } from "@/types";

interface ViewportOptions {
  enabled: boolean;
  sessionId?: string;
  directory?: string;
  query: AssetQuery;
  revision?: number | null;
  total: number;
  prefix: AssetSummary[];
  fetchingNext: boolean;
  hidden: Set<string>;
  selectedIds: string[];
}

interface Source {
  sessionId: string;
  directory: string;
  query: AssetQuery;
  revision: number;
  total: number;
}

interface Intent {
  first: number;
  last: number;
  target: number;
  additive?: boolean;
  selection: string[];
}

interface Cache {
  source?: Source;
  pages: Map<number, AssetSummary[]>;
  viewport: number[];
  intent?: Intent;
  running?: number;
  failures?: Map<number, string>;
}

export interface ViewportAssets {
  /** Dense, ordered items for actions on a selection. Use at() for virtual positions. */
  loaded: AssetSummary[];
  /** Ordered page references beyond the sequential prefix for background work. */
  remotePages: AssetSummary[][];
  at: (index: number) => AssetSummary | undefined;
  indexOf: (id?: string) => number | undefined;
  request: (first: number, last: number, center: number) => void;
  step: (index: number) => void;
  range: (id: string, additive: boolean) => void;
  error?: string;
  retry: () => void;
  busy: boolean;
}

function empty(source?: Source): Cache {
  return { source, pages: new Map(), viewport: [] };
}

function wants(cache: Cache, offset: number): boolean {
  return cache.viewport.includes(offset) || Boolean(cache.intent &&
    offset <= cache.intent.last && offset + cache.source!.query.pageSize > cache.intent.first);
}

// Keep the sequential React Query prefix authoritative. Only the current
// viewport and explicit user selections may hold pages ahead of that prefix.
export function useViewportAssets({
  enabled, sessionId, directory, query, revision, total, prefix, fetchingNext, hidden, selectedIds,
}: ViewportOptions): ViewportAssets | undefined {
  const source = useMemo(() => enabled && sessionId && directory && revision != null && total >= 10_000
    ? { sessionId, directory, query, revision, total } : undefined,
  [enabled, sessionId, directory, query, revision, total]);
  const [stored, setCache] = useState<Cache>(() => empty(source));
  const cache = stored.source === source ? stored : empty(source);
  if (stored !== cache) setCache(cache);
  const { pages, viewport, running, failures } = cache;
  const intent = cache.intent?.selection === selectedIds ? cache.intent : undefined;
  const size = query.pageSize;
  const pageOf = useCallback((index: number) => Math.floor(index / size) * size, [size]);

  const projection = useMemo(() => {
    if (!source) return;
    const loaded = pages.size ? prefix.slice() : prefix;
    const remotePages: AssetSummary[][] = [];
    const removed: number[] = [];
    const remote = new Map<string, number>();
    if (hidden.size) prefix.forEach((item, index) => {
      if (hidden.has(item.path)) removed.push(index);
    });
    for (const offset of [...pages.keys()].sort((a, b) => a - b)) {
      if (offset < prefix.length) continue;
      const page = pages.get(offset)!;
      remotePages.push(page);
      page.forEach((item, index) => {
        loaded.push(item);
        if (hidden.has(item.path)) removed.push(offset + index);
        else remote.set(item.id, offset + index);
      });
    }
    const raw = (index: number) => {
      for (const skipped of removed) {
        if (skipped > index) break;
        index++;
      }
      return index;
    };
    const atRaw = (index: number) => index < prefix.length
      ? prefix[index] : pages.get(pageOf(index))?.[index % size];
    const find = (id?: string) => id ? remote.get(id) ?? prefix.findIndex(item => item.id === id) : -1;
    return {
      loaded, remotePages, raw, find, atRaw,
      at: (index: number) => atRaw(raw(index)),
      indexOf: (id?: string) => {
        const index = find(id);
        if (index < 0 || removed.includes(index)) return undefined;
        return index - removed.filter(skipped => skipped < index).length;
      },
    };
  }, [source, prefix, hidden, pages, pageOf, size]);

  const request = useCallback((first: number, last: number, center: number) => {
    if (!projection || prefix.length === total) return;
    const start = pageOf(projection.raw(first));
    const end = pageOf(Math.min(total - 1, projection.raw(last)));
    const focus = pageOf(Math.min(total - 1, projection.raw(center)));
    // Center first, then at most one overscan page on each side.
    const offsets = [focus, focus - size, focus + size].filter(offset =>
      offset >= prefix.length && offset >= start && offset <= end);
    setCache(previous => {
      if (source !== previous.source || (offsets.length === previous.viewport.length &&
          offsets.every((offset, i) => offset === previous.viewport[i]))) return previous;
      return { ...previous, viewport: offsets };
    });
  }, [projection, pageOf, source, size, total, prefix.length]);

  useEffect(() => {
    if (!source) return;
    const pinned = new Set(selectedIds);
    const obsolete = [...pages].filter(([offset, items]) => offset < prefix.length ||
      (!wants(cache, offset) && !items.some(item => pinned.has(item.id) || hidden.has(item.path))));
    const failed = failures && [...failures].filter(([offset]) => offset >= prefix.length && wants(cache, offset));
    if (!obsolete.length && cache.intent === intent && failed?.length === failures?.size) return;
    setCache(previous => {
      if (previous !== cache) return previous;
      const keep = obsolete.length ? new Map(pages) : pages;
      for (const [offset] of obsolete) keep.delete(offset);
      return { ...previous, pages: keep, intent, failures: failed?.length ? new Map(failed) : undefined };
    });
  }, [cache, failures, hidden, intent, pages, prefix.length, selectedIds, source]);

  const missing = (offset: number) => offset >= prefix.length && !pages.has(offset);
  let selectionPage: number | undefined;
  if (intent) {
    for (let offset = pageOf(intent.first); offset <= intent.last; offset += size) {
      if (missing(offset)) { selectionPage = offset; break; }
    }
  }
  const needed = viewport.find(missing) ?? selectionPage;
  // A failed edge page cannot block a newer center. Remember both failures
  // across reversals so scrolling across their boundary never retries them.
  const failure = needed === undefined ? undefined : failures?.get(needed);
  // A background append may already be reading this exact page.
  const next = running ?? (failure !== undefined || (fetchingNext && needed === prefix.length) ? undefined : needed);
  useEffect(() => {
    if (!source || next === undefined) return;
    let cancelled = false;
    setCache(previous => ({ ...previous, running: next }));
    // Native calls cannot be interrupted. Finish one before starting the newest
    // requested offset, and discard obsolete results without queuing scrolls.
    void listAssets(source.sessionId, source.directory, source.query, next, source.revision)
      .then(page => {
        if (cancelled) return;
        if (page.snapshotRevision !== source.revision || page.total !== source.total ||
            page.items.length !== Math.min(size, source.total - next)) {
          throw new Error("Folder listing changed");
        }
        setCache(previous => {
          if (previous.source !== source) return previous;
          const pages = wants(previous, next) ? new Map(previous.pages).set(next, page.items) : previous.pages;
          return { ...previous, running: undefined, pages };
        });
      })
      .catch(error => {
        if (cancelled) return;
        setCache(previous => {
          if (previous.source !== source) return previous;
          if (!wants(previous, next)) return { ...previous, running: undefined };
          return { ...previous, running: undefined, failures: new Map(previous.failures).set(next, String(error)) };
        });
      });
    return () => { cancelled = true; };
  }, [source, next, size]);

  // Never compress a shift-selection across a gap. Resolve only the explicitly
  // requested span, and commit it only if its original anchor is still current.
  useEffect(() => {
    if (!intent || selectionPage !== undefined || !projection) return;
    const store = useWorkspaceStore.getState();
    if (intent.selection !== store.selectedIds) return;
    const target = projection.atRaw(intent.target);
    if (target && !hidden.has(target.path)) {
      if (intent.additive === undefined) store.select(target.id);
      else {
        const ordered: string[] = [];
        for (let index = intent.first; index <= intent.last; index++) {
          const item = projection.atRaw(index);
          if (item && !hidden.has(item.path)) ordered.push(item.id);
        }
        store.selectRange(ordered, target.id, intent.additive);
      }
    }
    setCache(previous => ({ ...previous, intent: undefined }));
  }, [intent, projection, selectionPage, hidden]);

  return useMemo<ViewportAssets | undefined>(() => projection ? {
    loaded: projection.loaded, remotePages: projection.remotePages,
    indexOf: projection.indexOf, at: projection.at, request,
    step(index) {
      const target = projection.raw(index);
      if (target < 0 || target >= total) return;
      setCache(previous => ({ ...previous, failures: undefined,
        intent: { target, first: target, last: target, selection: selectedIds } }));
    },
    range(id, additive) {
      const store = useWorkspaceStore.getState();
      const from = projection.find(store.activeId);
      const target = projection.find(id);
      if (from < 0 || target < 0) return store.select(id, additive);
      setCache(previous => ({ ...previous, failures: undefined, intent: {
        first: Math.min(from, target), last: Math.max(from, target), target, additive, selection: selectedIds,
      } }));
    },
    error: failure,
    retry: () => setCache(previous => ({ ...previous, failures: undefined })),
    busy: next !== undefined,
  } : undefined, [projection, request, selectedIds, total, failure, next]);
}
