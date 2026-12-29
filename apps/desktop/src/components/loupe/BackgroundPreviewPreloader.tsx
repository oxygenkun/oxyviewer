import { directoryWarmupDelay } from "@/lib/preview/directoryWarmup";
import { CandidateCursor, type CandidatePages } from "@/lib/browse/candidatePages";
import { useEffect, useRef } from "react";
import { preloadAssetThumbnail } from "@/lib/api";
import type { AssetSummary } from "@/types";
import { folderThumbnailKey, getFolderThumbnail, useFolderThumbnailGeneration } from "@/lib/cache/folderThumbnailCache";

interface BackgroundPreviewPreloaderProps {
  pages: CandidatePages;
}

/**
 * Sequentially warms the entire directory, including filtered-out files last.
 * Only one lowest-priority request is submitted at a time, keeping the queue
 * available for loupe, visible, and nearby work.
 */
export function BackgroundPreviewPreloader({ pages }: BackgroundPreviewPreloaderProps) {
  const failed = useRef(new Set<string>());
  const generation = useFolderThumbnailGeneration();
  const previousGeneration = useRef(generation);
  const cursor = useRef(new CandidateCursor());
  const resume = useRef<number | undefined>(undefined);
  const started = useRef(false);
  const active = useRef<{ key: string; page: number; controller: AbortController } | undefined>(undefined);
  const mounted = useRef(true);
  const pump = useRef<() => void>(() => undefined);

  pump.current = () => {
    if (!mounted.current || active.current || resume.current !== undefined) return;
    let asset: AssetSummary | undefined;
    // A replaced listing can already have every thumbnail in memory.
    // Yield between chunks even if no new request needs to be sent.
    for (let scanned = 0; scanned < 2048; scanned++) {
      const candidate = cursor.current.next();
      if (!candidate) return;
      if (!getFolderThumbnail(candidate) && !failed.current.has(folderThumbnailKey(candidate))) {
        asset = candidate;
        break;
      }
    }
    if (!asset) {
      resume.current = window.setTimeout(() => {
        resume.current = undefined;
        pump.current();
      }, 0);
      return;
    }

    const key = folderThumbnailKey(asset);
    const activeController = new AbortController();
    active.current = { key, page: cursor.current.pageIndex, controller: activeController };

    const delay = started.current ? 0 : 150;
    started.current = true;
    window.setTimeout(() => {
      void (directoryWarmupDelay() ?? Promise.resolve()).then(() => {
        activeController.signal.throwIfAborted();
        return preloadAssetThumbnail(asset, activeController.signal);
      })
        .catch((error) => {
          if (activeController.signal.aborted) return;
          console.warn(`[OxyPreview] background preload failed for ${asset.name}`, error);
          // Do not retry a permanently unreadable file every time another page
          // is appended to the candidate list.
          failed.current.add(key);
        })
        .finally(() => {
          active.current = undefined;
          pump.current();
        });
    }, delay);
  };

  useEffect(() => {
    const shared = cursor.current.update(pages);
    const job = active.current;
    if (job && job.page >= shared) {
      // A distant page can move as the sequential prefix grows. Follow the
      // same version across moves without scanning the unchanged prefix.
      const page = pages.findIndex((items, index) =>
        index >= shared && items.some(asset => folderThumbnailKey(asset) === job.key));
      if (page < 0) job.controller.abort();
      else job.page = page;
    }
    pump.current();
  }, [pages]);

  useEffect(() => {
    if (previousGeneration.current === generation) return;
    previousGeneration.current = generation;
    failed.current.clear();
    cursor.current.rewind();
    active.current?.controller.abort();
    pump.current();
  }, [generation]);

  useEffect(() => {
    mounted.current = true;
    pump.current();
    return () => {
      mounted.current = false;
      window.clearTimeout(resume.current);
      resume.current = undefined;
      cursor.current.rewind();
      active.current?.controller.abort();
    };
  }, []);

  return null;
}
