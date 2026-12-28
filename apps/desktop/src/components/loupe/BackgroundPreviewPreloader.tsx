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
  const controller = useRef<AbortController | undefined>(undefined);
  const currentKey = useRef<string | undefined>(undefined);
  const running = useRef(false);
  const mounted = useRef(true);
  const pump = useRef<() => void>(() => undefined);

  pump.current = () => {
    if (!mounted.current || running.current || resume.current !== undefined) return;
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
    running.current = true;
    currentKey.current = key;
    controller.current = activeController;

    const delay = started.current ? 0 : 150;
    started.current = true;
    window.setTimeout(() => {
      void Promise.resolve().then(() => {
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
          if (controller.current === activeController) controller.current = undefined;
          if (currentKey.current === key) currentKey.current = undefined;
          running.current = false;
          pump.current();
        });
    }, delay);
  };

  useEffect(() => {
    const appended = cursor.current.update(pages);
    const key = currentKey.current;
    if (!appended && key && !pages.some(page => page.some(asset => folderThumbnailKey(asset) === key))) {
      controller.current?.abort();
    }
    pump.current();
  }, [pages]);

  useEffect(() => {
    if (previousGeneration.current === generation) return;
    previousGeneration.current = generation;
    failed.current.clear();
    cursor.current.rewind();
    controller.current?.abort();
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
      controller.current?.abort();
    };
  }, []);

  return null;
}
