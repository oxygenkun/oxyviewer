import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { clearFolderThumbnails, discardFolderThumbnail, retainFolderThumbnail } from "@/lib/cache/folderThumbnailCache";
import {
  reconcilePreviewSchedule,
  releasePreviewSchedule,
  upsertPreviewSchedule,
} from "@/lib/api";
import {
  filmstripPreviewIntents,
  PreviewScheduleScope,
  type PreviewViewportCandidate,
  viewportPreviewIntents,
} from "./previewScheduling";

vi.mock("@/lib/api", () => ({
  reconcilePreviewSchedule: vi.fn(() => Promise.resolve(true)),
  releasePreviewSchedule: vi.fn(() => Promise.resolve(true)),
  upsertPreviewSchedule: vi.fn(() => Promise.resolve(true)),
}));

function asset(id: string): AssetSummary {
  return {
    id,
    path: `/photos/${id}.arw`,
    name: `${id}.arw`,
    extension: "arw",
    kind: "raw",
    sizeBytes: 1,
    modifiedAtMs: 1,
    hasSidecar: false,
  };
}

describe("preview scheduling policy", () => {
  beforeEach(() => {
    vi.useFakeTimers();
    vi.stubGlobal("requestAnimationFrame", (callback: FrameRequestCallback) => (
      setTimeout(() => callback(performance.now()), 0) as unknown as number
    ));
    vi.stubGlobal("cancelAnimationFrame", (id: number) => clearTimeout(id));
    vi.mocked(reconcilePreviewSchedule).mockClear();
    vi.mocked(releasePreviewSchedule).mockClear();
    vi.mocked(upsertPreviewSchedule).mockClear();
  });

  afterEach(() => {
    clearFolderThumbnails();
    vi.unstubAllGlobals();
    vi.useRealTimers();
  });

  it("places selection first, then visible and nearby viewport work", () => {
    const selected = asset("selected");
    const intents = viewportPreviewIntents([
      { asset: asset("left"), visible: true, distance: 30 },
      { asset: selected, visible: true, distance: 0 },
      { asset: asset("right"), visible: true, distance: 20 },
      { asset: asset("nearby"), visible: false, distance: 10 },
    ], selected);

    expect(intents.map((intent) => [intent.path, intent.priority, intent.rank])).toEqual([
      ["/photos/selected.arw", "loupe", 0],
      ["/photos/right.arw", "visible", 0],
      ["/photos/left.arw", "visible", 1],
      ["/photos/nearby.arw", "nearby", 0],
    ]);
  });

  it("does not keep an off-screen selection ahead of the new viewport", () => {
    const selected = asset("old-selection");
    const intents = viewportPreviewIntents([
      { asset: asset("new-visible"), visible: true, distance: 0 },
      { asset: selected, visible: false, distance: 100 },
    ], selected);

    expect(intents.map((intent) => [intent.path, intent.priority, intent.rank])).toEqual([
      ["/photos/new-visible.arw", "visible", 0],
      ["/photos/old-selection.arw", "nearby", 0],
    ]);
  });

  it("demotes filmstrip overscan while retaining the loupe selection", () => {
    const selected = asset("selected");
    const oldVisible = asset("old-visible");
    const newVisible = asset("new-visible");
    const intents = filmstripPreviewIntents([
      { asset: oldVisible, visible: false, distance: 200 },
      { asset: newVisible, visible: true, distance: 0 },
    ], selected);
    expect(intents.map(({ path, priority }) => [path, priority])).toEqual([
      [selected.path, "loupe"], [newVisible.path, "visible"], [oldVisible.path, "nearby"],
    ]);
    expect(filmstripPreviewIntents([
      { asset: selected, visible: true, distance: 0 },
    ], selected)).toHaveLength(1);
  });

  const retain = (photo: AssetSummary) => retainFolderThumbnail(photo,
    { naturalWidth: 64, naturalHeight: 48, src: "blob:ready" } as HTMLImageElement,
    undefined, undefined, new Blob());

  it("orders only missing copies without losing rank around a retained selection", async () => {
    const scope = new PreviewScheduleScope("grid");
    const [left, active, right, near] = ["left", "active", "right", "near"].map(asset);
    await Promise.all([retain(active), retain(near), retain({ ...right, modifiedAtMs: 2 })]);
    const items = [left, active, right, near].map((photo, distance) => ({
      asset: photo, visible: photo !== near, distance,
    }));
    const stop = scope.reconcileViewport(items, window => viewportPreviewIntents(window, active));
    const latest = async () => {
      await vi.advanceTimersByTimeAsync(60);
      return vi.mocked(reconcilePreviewSchedule).mock.calls.at(-1)?.[2];
    };
    const all = viewportPreviewIntents(items, active);
    expect(await latest()).toEqual(all.slice(1, 3));
    discardFolderThumbnail(near.path);
    expect(await latest()).toEqual(all.slice(1));
    discardFolderThumbnail(active.path);
    expect(await latest()).toEqual(all);
    stop?.();
  });

  it("retains the loupe priority in a partially warm filmstrip across reversal and reset", async () => {
    const scope = new PreviewScheduleScope("filmstrip");
    const [active, cold, warm] = ["active", "cold", "warm"].map(asset);
    await Promise.all([retain(active), retain(warm)]);
    const items = [active, cold, warm].map((photo, distance) => ({
      asset: photo, visible: true, distance,
    }));
    const order = (window: readonly PreviewViewportCandidate[]) => filmstripPreviewIntents(window, active);
    const previous = scope.reconcileViewport(items, order);
    previous?.();
    const reverse = [...items].reverse();
    const stop = scope.reconcileViewport(reverse, order);
    await vi.advanceTimersByTimeAsync(60);
    const calls = vi.mocked(reconcilePreviewSchedule).mock.calls;
    expect(calls).toHaveLength(1);
    expect(calls[0][2]).toEqual(order(reverse).filter(item => item.path !== warm.path));
    clearFolderThumbnails();
    await vi.advanceTimersByTimeAsync(60);
    expect(calls[1][2]).toEqual(order(reverse));
    stop?.();
  });

  it("keeps the selected filmstrip base while warm and resumes ordering on source replacement", async () => {
    const scope = new PreviewScheduleScope("filmstrip");
    const active = asset("active");
    const visible = asset("visible");
    const items = [{ asset: visible, visible: true, distance: 0 }];
    await retain(visible);
    const stop = scope.reconcileViewport(items, window => filmstripPreviewIntents(window, active));
    await vi.advanceTimersByTimeAsync(60);
    const calls = vi.mocked(reconcilePreviewSchedule).mock.calls;
    expect(calls[0][2]).toEqual([{ path: active.path, level: "thumbnail", priority: "loupe", rank: 0 }]);
    await retain({ ...visible, modifiedAtMs: 2 });
    await vi.advanceTimersByTimeAsync(60);
    expect(calls[1][2]).toEqual(filmstripPreviewIntents(items, active));
    stop?.();
  });

  it("coalesces same-frame snapshots and skips identical content", async () => {
    const scope = new PreviewScheduleScope("test", { minDispatchIntervalMs: 50 });
    const first = viewportPreviewIntents([
      { asset: asset("a"), visible: true, distance: 0 },
    ], undefined);
    const latest = viewportPreviewIntents([
      { asset: asset("b"), visible: true, distance: 0 },
    ], undefined);

    scope.reconcile(first);
    scope.reconcile(latest);
    scope.reconcile(latest);
    await vi.advanceTimersByTimeAsync(0);

    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);
    expect(reconcilePreviewSchedule).toHaveBeenCalledWith(
      scope.id,
      1,
      latest,
      { action: "release", priority: null, placement: null },
    );
  });

  it("rate-limits continuous viewport updates and keeps the newest snapshot", async () => {
    const scope = new PreviewScheduleScope("test", { minDispatchIntervalMs: 50 });
    const snapshot = (id: string) => viewportPreviewIntents([
      { asset: asset(id), visible: true, distance: 0 },
    ], undefined);

    scope.reconcile(snapshot("a"));
    await vi.advanceTimersByTimeAsync(0);
    scope.reconcile(snapshot("b"));
    scope.reconcile(snapshot("c"));

    await vi.advanceTimersByTimeAsync(49);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);
    await vi.advanceTimersByTimeAsync(1);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(2);
    expect(reconcilePreviewSchedule).toHaveBeenLastCalledWith(
      scope.id,
      2,
      snapshot("c"),
      { action: "release", priority: null, placement: null },
    );
  });

  it("applies bridge backpressure while retaining the latest pending snapshot", async () => {
    let resolveFirst: ((value: boolean) => void) | undefined;
    vi.mocked(reconcilePreviewSchedule).mockImplementationOnce(() => (
      new Promise((resolve) => { resolveFirst = resolve; })
    ));
    const scope = new PreviewScheduleScope("test", { minDispatchIntervalMs: 50 });
    const snapshot = (id: string) => viewportPreviewIntents([
      { asset: asset(id), visible: true, distance: 0 },
    ], undefined);

    scope.reconcile(snapshot("a"));
    await vi.advanceTimersByTimeAsync(0);
    scope.reconcile(snapshot("b"));
    scope.reconcile(snapshot("c"));
    await vi.advanceTimersByTimeAsync(500);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);

    resolveFirst?.(true);
    await vi.advanceTimersByTimeAsync(0);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(2);
    expect(reconcilePreviewSchedule).toHaveBeenLastCalledWith(
      scope.id,
      2,
      snapshot("c"),
      { action: "release", priority: null, placement: null },
    );
  });

  it("skips a round trip back to the accepted range but preserves intervening point operations", async () => {
    const scope = new PreviewScheduleScope("grid");
    const first = viewportPreviewIntents([{ asset: asset("a"), visible: true, distance: 0 }], undefined);
    const away = viewportPreviewIntents([{ asset: asset("b"), visible: true, distance: 0 }], undefined);
    scope.reconcile(first);
    await vi.advanceTimersByTimeAsync(0);
    scope.reconcile(away);
    scope.reconcile(first);
    await vi.advanceTimersByTimeAsync(60);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);
    scope.releaseTask(first[0].path, "thumbnail");
    scope.reconcile(first);
    await vi.advanceTimersByTimeAsync(120);
    expect(releasePreviewSchedule).toHaveBeenCalledTimes(1);
    expect(vi.mocked(reconcilePreviewSchedule).mock.calls.map(call => call[1])).toEqual([1, 3]);
  });

  it.each([true, false])("checks an in-flight reversal against the actual reply (%s)", async accepted => {
    let finish!: (value: boolean) => void;
    vi.mocked(reconcilePreviewSchedule).mockImplementationOnce(() => new Promise(resolve => { finish = resolve; }));
    const scope = new PreviewScheduleScope("grid");
    const items = viewportPreviewIntents([{ asset: asset("a"), visible: true, distance: 0 }], undefined);
    scope.reconcile(items);
    await vi.advanceTimersByTimeAsync(0);
    scope.reconcile([]);
    scope.reconcile(items);
    finish(accepted);
    await vi.advanceTimersByTimeAsync(60);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(accepted ? 1 : 2);
  });

  it("allows the next identical viewport after a failed dispatch without looping on errors", async () => {
    vi.mocked(reconcilePreviewSchedule).mockRejectedValueOnce(new Error("bridge unavailable"));
    const scope = new PreviewScheduleScope("grid");
    scope.reconcile([]);
    await vi.advanceTimersByTimeAsync(500);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);
    scope.reconcile([]);
    await vi.advanceTimersByTimeAsync(60);
    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(2);
  });

  it("drops queued viewport updates when the scope is released", async () => {
    const scope = new PreviewScheduleScope("test", { minDispatchIntervalMs: 50 });
    scope.reconcile(viewportPreviewIntents([
      { asset: asset("a"), visible: true, distance: 0 },
    ], undefined));
    scope.release();
    await vi.advanceTimersByTimeAsync(0);

    expect(reconcilePreviewSchedule).toHaveBeenCalledTimes(1);
    expect(reconcilePreviewSchedule).toHaveBeenCalledWith(
      scope.id,
      1,
      [],
      { action: "release", priority: null, placement: null },
    );
  });
});
