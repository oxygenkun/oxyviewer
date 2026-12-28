import { beforeEach, expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { activatePerfProbe, perfMark } from "./perfProbe";
import { runMixedBrowse } from "./mixedBrowse";

const mocks = vi.hoisted(() => ({
  add: vi.fn(), scan: vi.fn(), zoom: vi.fn(), play: vi.fn(), stop: vi.fn(), select: vi.fn(),
  snapshot: vi.fn(), tags: vi.fn(),
}));
vi.mock("@/lib/api", () => ({
  addLibraryRoot: mocks.add, getTagScanStatus: mocks.tags, startTagScan: mocks.scan,
}));
vi.mock("@/lib/desktopInvoke", () => ({ invoke: mocks.snapshot }));
vi.mock("@/store", () => ({ useWorkspaceStore: { getState: () => ({ select: mocks.select }) } }));
vi.mock("./loupeZoomProbe", () => ({ runEarlyZoomProbe: mocks.zoom }));
vi.mock("./videoPlayback", () => ({ exerciseVideoPlayback: mocks.play }));

const name = "playback.y4m";
const assets = Array.from({ length: 30 }, (_, i) => ({ id: String(i), kind: "jpeg" } as AssetSummary))
  .concat({ id: "movie", kind: "video", name } as AssetSummary);
const idle = { queues: [{ name: "libraryIndex", active: [], pending: [] }], staleQueues: [] };

beforeEach(() => {
  vi.resetAllMocks();
  activatePerfProbe();
  mocks.snapshot.mockResolvedValue(idle);
  mocks.tags.mockResolvedValue({ running: false, processed: 30 });
  mocks.play.mockReturnValue(mocks.stop);
  mocks.select.mockImplementation(() => perfMark("video:closed", { assetName: name }));
});

it("releases playback before resuming zoom and waits for a fresh index sample", async () => {
  mocks.snapshot.mockResolvedValueOnce(idle).mockResolvedValueOnce(idle).mockResolvedValueOnce(idle)
    .mockResolvedValueOnce({ ...idle, staleQueues: ["libraryIndex"] });
  const { signal } = new AbortController();
  await runMixedBrowse("fixture", assets, signal, "mixed-browse");
  expect(mocks.add).toHaveBeenCalledWith("fixture");
  expect(mocks.scan).toHaveBeenCalledWith("fixture");
  expect(mocks.snapshot).toHaveBeenCalledTimes(5);
  expect(mocks.zoom.mock.calls[0][0]).toEqual(assets.slice(0, 4));
  expect(mocks.select).toHaveBeenCalledWith("movie");
  expect(mocks.stop.mock.invocationCallOrder[0]).toBeLessThan(mocks.zoom.mock.invocationCallOrder[1]);
  expect(mocks.zoom.mock.calls[1]).toEqual([assets.slice(4, 30), signal, "loupe-early", 4]);
});

it("does not add background work in the control and cleans up interrupted playback", async () => {
  const controller = new AbortController();
  mocks.select.mockImplementation(() => {
    perfMark("video:closed", { assetName: "other" });
    controller.abort(new Error("interrupted"));
  });
  await expect(runMixedBrowse("fixture", assets, controller.signal, "mixed-control")).rejects.toThrow("interrupted");
  expect(mocks.zoom).toHaveBeenCalledTimes(1);
  expect(mocks.add).not.toHaveBeenCalled();
  expect(mocks.scan).not.toHaveBeenCalled();
  expect(mocks.stop).toHaveBeenCalledOnce();
});
