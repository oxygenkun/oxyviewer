import { imageSourceKey } from "./preview";
import type { AssetSummary, PreviewPriority, PreviewResult } from "@/types";
import { releaseUnretainedMediaResource } from "@/lib/cache/mediaResourceLease";

type Result = PreviewResult | undefined;
type Start = (signal: AbortSignal, priority: PreviewPriority, rank: number) => Promise<Result>;

interface Consumer {
  priority: PreviewPriority;
  rank: number;
  resolve: (result: Result) => void;
  reject: (error: unknown) => void;
  unsubscribe: () => void;
}

interface Request {
  key: string;
  path: string;
  controller: AbortController;
  consumers: Set<Consumer>;
  settled: boolean;
  updatePriority?: () => void;
}

const tiers: Record<PreviewPriority, number> = { loupe: 0, visible: 1, nearby: 2, preload: 3 };
const byPriority = (left: Consumer, right: Consumer) =>
  tiers[left.priority] - tiers[right.priority] || left.rank - right.rank;
const parentDirectory = (path: string) => path.replace(/[\\/][^\\/]+$/, "").toLocaleLowerCase();

/** Share only in-flight thumbnail work; projections remain the result cache. */
class SharedThumbnailRequests {
  private readonly requests = new Map<string, Request>();

  private readonly pending: { request: Request; start: Start; updatePriority: () => void }[] = [];
  private readonly demoted = new Set<Request>();
  private epoch = 0;
  private scopeId?: string;

  request(
    asset: AssetSummary,
    signal: AbortSignal | undefined,
    priority: PreviewPriority,
    rank: number,
    start: Start,
    reconcile: (scope: string, epoch: number, paths: string[]) => Promise<boolean>,
  ): Promise<Result> {
    if (signal?.aborted) return Promise.reject(signal.reason);
    const key = imageSourceKey(asset);
    let request = this.requests.get(key);
    const fresh = !request;
    if (!request) {
      request = { key, path: asset.path, controller: new AbortController(), consumers: new Set(),
        settled: false };
      this.requests.set(key, request);
    }
    const shared = request;
    // A request submitted by the viewport otherwise keeps its initial tier
    // when the viewport releases it and only the folder warmer remains.
    const updatePriority = () => {
      const backgroundOnly = shared.consumers.size > 0
        && [...shared.consumers].every(c => c.priority === "preload");
      if (this.demoted.has(shared) === backgroundOnly) return;
      if (backgroundOnly) this.demoted.add(shared);
      else this.demoted.delete(shared);
      this.scopeId ??= `thumbnail-fallback:${crypto.randomUUID()}`;
      const paths = new Set([...this.demoted].map(r => r.path));
      void reconcile(this.scopeId, ++this.epoch, [...paths]).catch(() => undefined);
    };
    const result = new Promise<Result>((resolve, reject) => {
      const consumer: Consumer = { priority, rank, resolve, reject, unsubscribe: () => {} };
      const abort = () => {
        consumer.unsubscribe();
        shared.consumers.delete(consumer);
        reject(signal?.reason ?? new DOMException("Aborted", "AbortError"));
        // StrictMode/query replacement may subscribe again in this same turn.
        queueMicrotask(() => {
          if (!shared.settled && shared.consumers.size === 0) this.cancel(shared);
          shared.updatePriority?.();
        });
      };
      consumer.unsubscribe = () => signal?.removeEventListener("abort", abort);
      shared.consumers.add(consumer);
      shared.updatePriority?.();
      signal?.addEventListener("abort", abort, { once: true });
    });
    if (fresh) {
      // Cards above the viewport can mount first. Order the current
      // burst before an offscreen lookup can occupy a native worker.
      this.pending.push({ request: shared, start, updatePriority });
      if (this.pending.length === 1) queueMicrotask(() => this.flush());
    }
    return result;
  }

  private flush(): void {
    const pending = this.pending.splice(0).flatMap(item => {
      if (item.request.settled) return [];
      const [first] = [...item.request.consumers].sort(byPriority);
      if (first) return [{ ...item, first }];
      // A subscriber can rejoin before deferred abort cleanup. Remove
      // skipped work now so a replacement gets its own dispatch.
      this.cancel(item.request);
      return [];
    });
    pending.sort((a, b) => byPriority(a.first, b.first));
    for (const { request, start, updatePriority, first } of pending) {
      if (request.settled) continue;
      if (!request.consumers.size) {
        this.cancel(request);
        continue;
      }
      if (first.priority !== "preload") request.updatePriority = updatePriority;
      void start(request.controller.signal, first.priority, first.rank).then(
        value => this.finish(request, { value }),
        (error: unknown) => this.finish(request, { error }),
      );
    }
  }

  invalidate(directory?: string): void {
    const normalized = directory?.replace(/[\\/]+$/, "").toLocaleLowerCase();
    for (const request of this.requests.values()) {
      if (normalized === undefined || parentDirectory(request.path) === normalized) this.cancel(request);
    }
  }

  invalidatePath(path: string): void {
    for (const request of this.requests.values()) {
      if (request.path === path) this.cancel(request);
    }
  }

  private cancel(request: Request): void {
    if (request.settled) return;
    const error = new DOMException("Thumbnail request cancelled", "AbortError");
    request.controller.abort(error);
    this.finish(request, { error });
  }

  private finish(request: Request, outcome: { value: Result } | { error: unknown }): void {
    const consumers = [...request.consumers];
    request.consumers.clear();
    request.settled = true;
    request.updatePriority?.();
    if (this.requests.get(request.key) === request) this.requests.delete(request.key);
    for (const consumer of consumers) {
      consumer.unsubscribe();
      if ("error" in outcome) consumer.reject(outcome.error);
      else consumer.resolve(outcome.value);
    }
    if (!consumers.length && "value" in outcome && outcome.value?.resource) {
      releaseUnretainedMediaResource(outcome.value.resource.resourceId);
    }
  }
}

export const sharedThumbnailRequests = new SharedThumbnailRequests();
