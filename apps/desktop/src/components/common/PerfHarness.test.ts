import { beforeEach, describe, expect, it, vi } from "vitest";

describe("full HEIF performance completion", () => {
  beforeEach(() => vi.resetModules());

  it("accepts a displayed artifact or a fully painted native frame for the selected photo", async () => {
    const { watchCompletion } = await import("./PerfHarness");
    const { activatePerfProbe, perfMark } = await import("@/lib/diagnostics/perfProbe");
    activatePerfProbe();
    const finish = vi.fn();
    const stop = watchCompletion({
      awaitMarks: ["image:loaded@full|heif:all-tiles-painted"], selectName: "photo.HIF", scrollToEnd: false,
    }, finish);
    perfMark("image:loaded", { assetName: "other.HIF", large: true, stage: "full" });
    perfMark("image:loaded", { assetName: "photo.HIF", large: true, stage: "thumbnail" });
    expect(finish).not.toHaveBeenCalled();
    perfMark("heif:all-tiles-painted", { assetName: "photo.HIF", allSettled: true, failed: 1, canvasVisibility: "visible" });
    expect(finish).not.toHaveBeenCalled();
    perfMark("heif:all-tiles-painted", { assetName: "photo.HIF", allSettled: true, failed: 0, canvasVisibility: "hidden" });
    expect(finish).not.toHaveBeenCalled();
    perfMark("heif:all-tiles-painted", { assetName: "photo.HIF", allSettled: true, failed: 0, canvasVisibility: "visible" });
    expect(finish).toHaveBeenCalledExactlyOnceWith("complete");
    stop();
  });

  it("accepts a full cached image independently of native tile marks", async () => {
    const { watchCompletion } = await import("./PerfHarness");
    const { activatePerfProbe, perfMark } = await import("@/lib/diagnostics/perfProbe");
    activatePerfProbe();
    perfMark("image:loaded", { assetName: "photo.HIF", large: true, stage: "full" });
    const finish = vi.fn();
    watchCompletion({
      awaitMarks: ["image:loaded@full|heif:all-tiles-painted"], selectName: "photo.HIF", scrollToEnd: false,
    }, finish);
    expect(finish).toHaveBeenCalledExactlyOnceWith("complete");
  });
});

describe("incremental performance completion", () => {
  beforeEach(() => vi.resetModules());

  it("reads history once and accepts multiple conditions from the same live event", async () => {
    const { watchCompletion } = await import("./PerfHarness");
    const probe = await import("@/lib/diagnostics/perfProbe");
    const snapshot = vi.spyOn(probe, "perfSnapshot");
    probe.activatePerfProbe();
    probe.perfMark("first");
    const finish = vi.fn(() => probe.perfMark("harness:done"));
    watchCompletion({
      awaitMarks: ["first", "image:loaded@thumbnail", "image:loaded@large=false"],
      selectName: null, scrollToEnd: true,
    }, finish);
    for (let i = 0; i < 1000; i++) probe.perfMark("preview:queued");
    expect(finish).not.toHaveBeenCalled();
    probe.perfMark("image:loaded", { large: false, stage: "thumbnail" });
    expect(finish).toHaveBeenCalledExactlyOnceWith("complete");
    expect(snapshot).toHaveBeenCalledTimes(1);
    snapshot.mockRestore();
  });

  it.each([true, false])("keeps failures terminal, including during replay (%s)", async (replay) => {
    const { watchCompletion } = await import("./PerfHarness");
    const { activatePerfProbe, perfMark } = await import("@/lib/diagnostics/perfProbe");
    activatePerfProbe();
    const finish = vi.fn();
    if (replay) {
      perfMark("ready");
      perfMark("resource:stress-failed");
    }
    watchCompletion({ awaitMarks: ["ready"], selectName: null, scrollToEnd: false }, finish);
    perfMark("resource:stress-failed");
    perfMark("ready");
    expect(finish).toHaveBeenCalledExactlyOnceWith("failed");
  });
});
