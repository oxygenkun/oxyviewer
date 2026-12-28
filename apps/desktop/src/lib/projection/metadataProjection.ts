import { create } from "zustand";
import type { AssetSummary, MetadataPatch, MetadataProjection } from "@/types";

function parentDirectory(path: string): string {
  return path.replace(/[\\/][^\\/]+$/, "").toLocaleLowerCase();
}

const projectedAssets = new WeakMap<AssetSummary, AssetSummary>();
const pendingNotifications = new Map<string, MetadataProjection>();
let notificationFrame: number | undefined;
let notificationTimer: ReturnType<typeof setTimeout> | undefined;

export function queueMetadataProjection(projection: MetadataProjection): void {
  const pending = pendingNotifications.get(projection.path);
  if (!pending || projection.stateRevision > pending.stateRevision) pendingNotifications.set(projection.path, projection);
  if (notificationTimer !== undefined) return;
  notificationFrame = requestAnimationFrame(flushMetadataProjections);
  notificationTimer = setTimeout(flushMetadataProjections, 32);
}

export function flushMetadataProjections(): void {
  if (notificationFrame !== undefined) cancelAnimationFrame(notificationFrame);
  if (notificationTimer !== undefined) clearTimeout(notificationTimer);
  notificationFrame = undefined;
  notificationTimer = undefined;
  const projections = [...pendingNotifications.values()];
  pendingNotifications.clear();
  if (projections.length) acceptMetadataProjections(projections);
}

interface MetadataProjectionState {
  records: Record<string, MetadataProjection>;
  accept: (projection: MetadataProjection) => void;
  acceptMany: (projections: readonly MetadataProjection[]) => void;
  invalidateDirectory: (directory: string) => void;
}

/** Read-only mirror of projections committed by the Rust coordinator. */
export const useMetadataProjectionStore = create<MetadataProjectionState>((set) => ({
  records: {},
  accept: (projection) => set((state) => {
    const current = state.records[projection.path];
    if (current && current.stateRevision >= projection.stateRevision) return state;
    return { records: { ...state.records, [projection.path]: projection } };
  }),
  acceptMany: (projections) => set((state) => {
    let records = state.records;
    for (const projection of projections) {
      const current = records[projection.path];
      if (current && current.stateRevision >= projection.stateRevision) continue;
      if (records === state.records) records = { ...state.records };
      records[projection.path] = projection;
    }
    return records === state.records ? state : { records };
  }),
  invalidateDirectory: (directory) => set((state) => {
    const normalized = directory.replace(/[\\/]+$/, "").toLocaleLowerCase();
    return {
      records: Object.fromEntries(Object.entries(state.records).filter(([path]) => {
        return parentDirectory(path) !== normalized;
      })),
    };
  }),
}));

export function acceptMetadataProjection(projection: MetadataProjection) {
  useMetadataProjectionStore.getState().accept(projection);
}

export function acceptMetadataProjections(projections: readonly MetadataProjection[]) {
  useMetadataProjectionStore.getState().acceptMany(projections);
}

export function applyMetadataProjectionPatch(paths: string[], patch: MetadataPatch) {
  const selectedPaths = new Set(paths);
  useMetadataProjectionStore.setState((state) => {
    let changed = false;
    const records = { ...state.records };
    for (const [path, current] of Object.entries(records)) {
      if (!selectedPaths.has(path)) continue;
      records[path] = {
        ...current,
        ...(Object.hasOwn(patch, "rating") ? { rating: patch.rating ?? undefined } : {}),
        ...(Object.hasOwn(patch, "colorLabel")
          ? { colorLabel: patch.colorLabel ?? undefined }
          : {}),
        ...(Object.hasOwn(patch, "pickLabel")
          ? { pickLabel: patch.pickLabel ?? undefined }
          : {}),
      };
      changed = true;
    }
    return changed ? { records } : state;
  });
}

export function projectAssetMetadata(
  asset: AssetSummary,
  projection?: MetadataProjection,
): AssetSummary {
  if (!projection) return asset;
  const rating = projection.rating ?? undefined;
  const colorLabel = projection.colorLabel ?? undefined;
  const pickLabel = projection.pickLabel ?? undefined;
  if ((asset.rating ?? undefined) === rating && (asset.colorLabel ?? undefined) === colorLabel && (asset.pickLabel ?? undefined) === pickLabel) return asset;
  const previous = projectedAssets.get(asset);
  if (previous && previous.rating === rating && previous.colorLabel === colorLabel && previous.pickLabel === pickLabel) return previous;
  const projected = {
    ...asset,
    rating,
    colorLabel,
    pickLabel,
  };
  projectedAssets.set(asset, projected);
  return projected;
}

/** Subscribe only to one asset's visible fields; revision-only changes are inert. */
export function useAssetMetadata(asset: AssetSummary): AssetSummary {
  return useMetadataProjectionStore((state) => projectAssetMetadata(asset, state.records[asset.path]));
}

// Share only the outstanding visible IPC. A later visit must go back to
// Core even on a Ready hit, since the sidecar may have changed independently.
interface VisibleRequest { version: string; shared: boolean }
const visibleRequests = new Map<string, VisibleRequest>();

type VisibleRead = (paths: string[], priority: "visible") => Promise<MetadataProjection[]>;
const viewports = new Set<{ sources: ReadonlyMap<string, string>; read: VisibleRead }>();

export function observeVisibleMetadata(sources: ReadonlyMap<string, string>, read: VisibleRead) {
  const viewport = { sources, read };
  viewports.add(viewport);
  void requestVisibleMetadata(sources, read);
  return () => { viewports.delete(viewport); };
}

async function requestVisibleMetadata(
  sources: ReadonlyMap<string, string>,
  read: VisibleRead,
): Promise<void> {
  const batch = new Map<string, VisibleRequest>();
  for (const [path, version] of sources) {
    const pending = visibleRequests.get(path);
    if (pending?.version === version) {
      pending.shared = true;
      continue;
    }
    const request = { version, shared: false };
    visibleRequests.set(path, request);
    batch.set(path, request);
  }
  if (!batch.size) return;
  const retry = new Map<string, string>();
  try {
    const results = await read([...batch.keys()], "visible");
    acceptMetadataProjections(results.filter(({ path }) =>
      batch.has(path) && visibleRequests.get(path) === batch.get(path)));
  } catch {
    // A missing file can fail the entire native batch. Preserve the next
    // viewport's demand for overlapping paths, without retrying on our own.
    for (const [path, request] of batch) {
      if (!request.shared || visibleRequests.get(path) !== request) continue;
      if ([...viewports].some(view => view.sources.get(path) === request.version)) {
        retry.set(path, request.version);
      }
    }
  } finally {
    for (const [path, request] of batch) {
      if (visibleRequests.get(path) === request) visibleRequests.delete(path);
    }
  }
  if (retry.size) await requestVisibleMetadata(retry, read);
}

export function invalidateMetadataDirectory(directory: string) {
  const normalized = directory.replace(/[\\/]+$/, "").toLocaleLowerCase();
  for (const pending of [visibleRequests, pendingNotifications]) {
    for (const path of pending.keys()) {
      if (parentDirectory(path) === normalized) pending.delete(path);
    }
  }
  useMetadataProjectionStore.getState().invalidateDirectory(directory);
  for (const { sources, read } of viewports) {
    const visible = new Map([...sources].filter(([path]) => parentDirectory(path) === normalized));
    void requestVisibleMetadata(visible, read);
  }
}

export function invalidateMetadataAsset(path: string) {
  visibleRequests.delete(path);
  pendingNotifications.delete(path);
  useMetadataProjectionStore.setState((state) => {
    if (!state.records[path]) return state;
    const records = { ...state.records };
    delete records[path];
    return { records };
  });
}
