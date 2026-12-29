import { releaseMediaResource } from "@/lib/api";

// Projection/query results can be shared by a thumbnail and the loupe. The
// backend lease is per resource, not per component: only the last local owner
// may release it. Renewal and expired-resource recovery stay with each owner.
type Owners = { count: number };
export type MediaResourceOwners = Readonly<Owners>;
const owners = new Map<string, Owners>();
const pendingReleases = new Set<string>();

// Release makes an ID evictable, not necessarily invalid. A later reader
// may confirm this particular handoff using its normal renewal.
const RELEASE_HISTORY_LIMIT = 128;
const recentReleases = new Map<string, symbol>();
export function lastMediaRelease(id: string) {
  return recentReleases.get(id);
}

// Observing the current owner group does not retain a resource. Once its
// count reaches zero, reacquiring the same descriptor starts a new group.
export function mediaResourceOwners(resourceId: string): MediaResourceOwners | undefined {
  return owners.get(resourceId);
}

export function retainMediaResource(resourceId: string): () => void {
  let group = owners.get(resourceId);
  if (!group) {
    group = { count: 0 };
    owners.set(resourceId, group);
  }
  group.count++;
  let released = false;
  return () => {
    if (released) return;
    released = true;
    if (--group.count === 0) {
      owners.delete(resourceId);
      releaseUnretainedMediaResource(resourceId);
    }
  };
}

/** Also handles a result returned after its requesting component was disposed. */
export function releaseUnretainedMediaResource(resourceId: string): void {
  if (owners.has(resourceId) || pendingReleases.has(resourceId)) return;
  pendingReleases.add(resourceId);
  // StrictMode and effect replacement can relinquish and reclaim a resource
  // within one turn. Do not send a release between those two ownership changes.
  queueMicrotask(() => {
    pendingReleases.delete(resourceId);
    if (!owners.has(resourceId)) {
      recentReleases.delete(resourceId);
      recentReleases.set(resourceId, Symbol());
      if (recentReleases.size > RELEASE_HISTORY_LIMIT) recentReleases.delete(recentReleases.keys().next().value!);
      // Teardown must not produce an unhandled rejection during app shutdown.
      // If IPC fails, the backend's expiring lease remains the fallback.
      void releaseMediaResource(resourceId).catch(() => {});
    }
  });
}
