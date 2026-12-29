// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { listAssets } from "@/lib/api";
import { useWorkspaceStore } from "@/store";
import type { AssetQuery, AssetSummary, Page } from "@/types";
import { useViewportAssets, type ViewportAssets } from "./useViewportAssets";

vi.mock("@/lib/api", () => ({ listAssets: vi.fn() }));

const query: AssetQuery = { sort: "name", direction: "ascending", pageSize: 250 };
function asset(index: number): AssetSummary {
  return {
    id: String(index), path: `/photos/${index}.jpg`, name: `${index}.jpg`, extension: "jpg",
    kind: "jpeg", hasSidecar: false, sizeBytes: 1, modifiedAtMs: 0,
  };
}
function page(offset: number, snapshotRevision = 42): Page<AssetSummary> {
  return { items: Array.from({ length: 250 }, (_, i) => asset(offset + i)), total: 100000, snapshotRevision };
}
const prefix = page(0).items;
const hidden = new Set<string>();
let view: ViewportAssets | undefined;
let root: Root;

function Harness({ revision, enabled, sequential, removed, fetchingNext }: {
  revision: number | null; enabled: boolean; sequential: AssetSummary[]; removed: Set<string>; fetchingNext: boolean;
}) {
  const selected = useWorkspaceStore(state => state.selectedIds);
  view = useViewportAssets({
    enabled, sessionId: "session", directory: "/photos", query, revision, total: 100000,
    prefix: sequential, fetchingNext, hidden: removed, selectedIds: selected,
  });
  return null;
}

async function show(revision: number | null = 42, enabled = true, sequential = prefix, removed = hidden, fetchingNext = false) {
  await act(async () => root.render(<Harness revision={revision} enabled={enabled}
    sequential={sequential} removed={removed} fetchingNext={fetchingNext} />));
}

beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  root = createRoot(document.createElement("div"));
  useWorkspaceStore.getState().clearSelection();
  vi.mocked(listAssets).mockReset().mockImplementation(async (_session, _directory, _query, cursor, revision) =>
    page(cursor ?? 0, revision));
});

afterEach(async () => {
  await act(async () => root.unmount());
  vi.unstubAllGlobals();
  useWorkspaceStore.getState().clearSelection();
});

async function jump(index: number) {
  await act(async () => view!.request(index, index + 32, index + 16));
}

it("loads the 90,000th offset first, fences the revision and bounds the overscan", async () => {
  await show();
  await act(async () => view!.request(89730, 90400, 90010));
  expect(listAssets).toHaveBeenNthCalledWith(1, "session", "/photos", query, 90000, 42);
  expect(vi.mocked(listAssets).mock.calls.map(call => call[3])).toEqual([90000, 89750, 90250]);
  expect(view!.at(90001)?.id).toBe("90001");
  expect(view!.indexOf("90001")).toBe(90001);
  expect(view!.at(251)).toBeUndefined();
  expect(view!.remotePages.map(page => page[0].id)).toEqual(["89750", "90000", "90250"]);
  const remote = view!.remotePages[1];
  await show(42, true, prefix.concat(page(250).items));
  expect(view!.remotePages[1]).toBe(remote);
  await jump(40000);
  expect(view!.remotePages.map(page => page[0].id)).toEqual(["40000"]);
  expect(view!.loaded).toHaveLength(750);
  expect(view!.at(90001)).toBeUndefined();
  expect(view!.at(10)?.id).toBe("10");
});

it("coalesces scrolls behind one request and rejects an obsolete response", async () => {
  await show();
  let resolve!: (result: Page<AssetSummary>) => void;
  vi.mocked(listAssets).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await jump(90000);
  await jump(30000);
  await jump(60000);
  expect(listAssets).toHaveBeenCalledTimes(1);
  await act(async () => resolve(page(90000)));
  expect(vi.mocked(listAssets).mock.calls.map(call => call[3])).toEqual([90000, 60000]);
  expect(view!.at(90000)).toBeUndefined();
  expect(view!.at(60000)?.id).toBe("60000");
  expect(view!.busy).toBe(false);
});

it("loads the latest center after an in-flight page fails at the edge of the viewport", async () => {
  await show();
  let reject!: (error: Error) => void;
  vi.mocked(listAssets).mockReturnValueOnce(new Promise((_, fail) => { reject = fail; }));
  await jump(90000);
  await act(async () => view!.request(90236, 90272, 90255));
  expect(listAssets).toHaveBeenCalledTimes(1);
  await act(async () => reject(new Error("edge unavailable")));
  expect(vi.mocked(listAssets).mock.calls.map(call => call[3])).toEqual([90000, 90250]);
  expect(view!.at(90255)?.id).toBe("90255");
  expect(view!.at(90236)).toBeUndefined();
  expect(view!.error).toContain("edge unavailable");
  expect(view!.busy).toBe(false);
  await act(async () => view!.retry());
  expect(view!.at(90236)?.id).toBe("90236");
  expect(view!.error).toBeUndefined();
});

it("does not retry failed pages when reversing across their shared boundary", async () => {
  await show();
  vi.mocked(listAssets).mockRejectedValueOnce(new Error("first")).mockRejectedValueOnce(new Error("second"));
  await jump(90000);
  for (const center of [90255, 90245, 90255]) {
    await act(async () => view!.request(90236, 90272, center));
  }
  expect(vi.mocked(listAssets).mock.calls.map(call => call[3])).toEqual([90000, 90250]);
  expect(view!.busy).toBe(false);
  await act(async () => view!.request(90490, 90520, 90510));
  expect(view!.at(90510)?.id).toBe("90510");
  expect(view!.error).toContain("second");
  await jump(90000);
  expect(view!.at(90000)?.id).toBe("90000");
  expect(view!.error).toBeUndefined();
});

it("reuses an in-flight sequential append while allowing a distant jump", async () => {
  await show(42, true, prefix, hidden, true);
  await jump(250);
  expect(listAssets).not.toHaveBeenCalled();
  await jump(90000);
  expect(listAssets).toHaveBeenCalledExactlyOnceWith("session", "/photos", query, 90000, 42);
});

it("rejects old snapshots, reports a bad response and retries the requested page", async () => {
  await show();
  let resolve!: (result: Page<AssetSummary>) => void;
  vi.mocked(listAssets).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await jump(90000);
  await show(43);
  await act(async () => resolve(page(90000)));
  expect(view!.at(90000)).toBeUndefined();
  vi.mocked(listAssets).mockResolvedValueOnce(page(90000));
  await jump(90000);
  expect(view!.error).toBeTruthy();
  expect(view!.at(90000)).toBeUndefined();
  await act(async () => view!.retry());
  expect(view!.at(90000)?.id).toBe("90000");
  expect(view!.error).toBeUndefined();
  await show(null);
  expect(view).toBeUndefined();
  await show(42, false);
  expect(view).toBeUndefined();
});

it("preserves a remote anchor, fills shift-selection gaps, and steps across unloaded boundaries", async () => {
  await show();
  await jump(90000);
  await act(async () => useWorkspaceStore.getState().select("90249"));
  await jump(90750);
  expect(view!.indexOf("90249")).toBe(90249);
  await act(async () => view!.range("90750", false));
  expect(useWorkspaceStore.getState().selectedIds).toEqual(Array.from({ length: 502 }, (_, i) => String(90249 + i)));
  expect(view!.at(90510)?.id).toBe("90510");
  await act(async () => view!.step(91000));
  expect(useWorkspaceStore.getState().activeId).toBe("91000");
  expect(view!.indexOf("91000")).toBe(91000);
  expect(view!.at(90510)).toBeUndefined();
});

it.each(["step", "range"])("keeps a failed %s pending through a viewport change until retry", async action => {
  await show();
  await jump(90000);
  await act(async () => useWorkspaceStore.getState().select("90249"));
  await jump(90500);
  vi.mocked(listAssets).mockRejectedValueOnce(new Error("missing page"));
  await act(async () => action === "step" ? view!.step(90250) : view!.range("90500", false));
  await jump(91000);
  expect(view!.at(91000)?.id).toBe("91000");
  expect(view!.at(90250)).toBeUndefined();
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["90249"]);
  expect(view!.error).toContain("missing page");
  await act(async () => view!.retry());
  const expected = action === "step" ? ["90250"] : Array.from({ length: 252 }, (_, i) => String(90249 + i));
  expect(useWorkspaceStore.getState().selectedIds).toEqual(expected);
});

it("drops an in-flight range when the user selects another item", async () => {
  await show();
  await jump(90000);
  await act(async () => useWorkspaceStore.getState().select("90000"));
  await jump(91000);
  let resolve!: (result: Page<AssetSummary>) => void;
  vi.mocked(listAssets).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await act(async () => view!.range("91000", false));
  await act(async () => useWorkspaceStore.getState().select("91002"));
  await act(async () => resolve(page(90250)));
  expect(useWorkspaceStore.getState().selectedIds).toEqual(["91002"]);
  expect(view!.at(90251)).toBeUndefined();
  expect(listAssets).toHaveBeenCalledTimes(3);
});

it("accounts for optimistic removals and retires pages when sequential loading catches up", async () => {
  await show();
  await jump(500);
  const removed = new Set([asset(4).path, asset(510).path]);
  await show(42, true, prefix, removed);
  expect(view!.indexOf("510")).toBeUndefined();
  expect(view!.indexOf("511")).toBe(509);
  expect(view!.at(509)?.id).toBe("511");
  await show(42, true, [...prefix, ...page(250).items, ...page(500).items]);
  expect(view!.indexOf("511")).toBe(511);
  expect(view!.loaded).toHaveLength(750);
  expect(listAssets).toHaveBeenCalledTimes(1);
});

it("does not schedule a second copy of the first screen when scrolling back during a jump", async () => {
  await show();
  await jump(0);
  expect(listAssets).not.toHaveBeenCalled();
  let finish!: (result: Page<AssetSummary>) => void;
  vi.mocked(listAssets).mockReturnValueOnce(new Promise(done => { finish = done; }));
  await jump(90000);
  await jump(0);
  await act(async () => finish(page(90000)));
  expect(listAssets).toHaveBeenCalledExactlyOnceWith("session", "/photos", query, 90000, 42);
  expect(view!.loaded).toEqual(prefix);
  expect(view!.at(90000)).toBeUndefined();
  expect(view!.busy).toBe(false);
});
