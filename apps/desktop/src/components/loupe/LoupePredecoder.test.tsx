// @vitest-environment jsdom
import { act, useLayoutEffect, useState } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { collapsedBurstPaths } from "@/lib/browse/burstGroups";
import reversal from "../../../../../tests/shared/burst-reversal.json";
import cases from "../../../../../tests/shared/full-neighbors.json";
import { LoupePredecoder } from "./LoupePredecoder";

const mock = vi.hoisted(() => ({ decode: vi.fn(), heif: vi.fn(), reusable: vi.fn() }));
vi.mock("@/lib/preview/fullPredecode", () => ({ predecodeFullImage: mock.decode, canContinueFullPredecode: mock.reusable }));
vi.mock("@/lib/api", () => ({ isTauri: () => true }));
vi.mock("./HeifTileCanvas", () => ({ HeifTileCanvas: (props: unknown) => { mock.heif(props); return null; } }));
const asset = (id: string, kind = "jpeg") => ({ id, path: `/photos/${id}`, modifiedAtMs: 1, kind } as AssetSummary);
let root: Root;
let host: HTMLDivElement;
let pending: Array<{ signal: AbortSignal; resolve: () => void }>;
beforeEach(() => {
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  pending = [];
  mock.decode.mockReset().mockImplementation((_asset: AssetSummary, signal: AbortSignal) => new Promise<void>((resolve) => pending.push({ signal, resolve })));
  mock.heif.mockReset();
  mock.reusable.mockReturnValue(true);
  host = document.createElement("div");
  root = createRoot(host);
});
afterEach(async () => { await act(async () => root.unmount()); vi.unstubAllGlobals(); });
const render = async (assets: AssetSummary[], ready: boolean, count = assets.length, backward = false) => {
  await act(async () => root.render(<LoupePredecoder selection="current" activeIndex={backward ? assets.length : 0}
    getAsset={index => assets[backward ? index : index - 1]} count={count} backward={backward} ready={ready} displaySharpening />));
};
it("waits for the current presentation and advances one full image at a time", async () => {
  const assets = [asset("a"), asset("b"), asset("c")];
  await render(assets, false);
  expect(mock.decode).not.toHaveBeenCalled();
  await render(assets, true);
  expect(mock.decode).toHaveBeenCalledTimes(1);
  await act(async () => pending[0].resolve());
  expect(mock.decode).toHaveBeenCalledTimes(2);
  expect(mock.decode.mock.calls[1][0].id).toBe("b");
  await act(async () => pending[1].resolve());
  await act(async () => pending[2].resolve());
  expect(mock.decode).toHaveBeenCalledTimes(3);
});
it("cancels a removed candidate and prevents its late completion from advancing work", async () => {
  await render([asset("a"), asset("b")], true);
  await render([], true);
  expect(pending[0].signal.aborted).toBe(true);
  await act(async () => pending[0].resolve());
  expect(mock.decode).toHaveBeenCalledTimes(1);
});
it("waits for HEIF presentation rather than native completion", async () => {
  await render([asset("a", "heif"), asset("b")], true);
  const props = mock.heif.mock.calls.at(-1)![0];
  expect(props.priority).toBe("preload");
  await act(async () => props.onStatus("complete"));
  expect(mock.decode).not.toHaveBeenCalled();
  await act(async () => props.onPresentationReady());
  expect(mock.decode).toHaveBeenCalledTimes(1);
});

it("resolves backward slots in displayed order and does not replace a skipped video", async () => {
  const photos = [asset("outside"), asset("target"), asset("clip", "video")];
  await render(photos, true, 0, true);
  await render(photos, true, 1, true);
  expect(mock.decode).not.toHaveBeenCalled();
  await render(photos, true, 2, true);
  expect(mock.decode.mock.calls[0][0].id).toBe("target");
  await act(async () => pending[0].resolve());
  expect(mock.decode).toHaveBeenCalledTimes(1);
});

it("keeps the in-flight neighbor when a page refresh replaces summary objects", async () => {
  await render([asset("a")], true, 2);
  await render([{ ...asset("a"), rating: 4 }, asset("b")], true, 2);
  expect(mock.decode).toHaveBeenCalledTimes(1);
  expect(pending[0].signal.aborted).toBe(false);
  await act(async () => pending[0].resolve());
  expect(mock.decode.mock.calls.map(([candidate]) => candidate.id)).toEqual(["a", "b"]);
});

it("cancels a changed source even when the path and timestamp match", async () => {
  const before = { ...asset("a"), sizeBytes: 10 };
  const after = { ...before, sizeBytes: 20 };
  await render([before, asset("b")], true);
  await render([after, asset("b")], true);
  expect(pending[0].signal.aborted).toBe(true);
  await act(async () => pending[0].resolve());
  expect(mock.decode).toHaveBeenCalledTimes(2);
  await act(async () => pending[1].resolve());
  await render([{ ...after, sizeBytes: 30 }, asset("b")], true);
  expect(mock.decode.mock.calls.at(-1)![0].sizeBytes).toBe(30);
});

it("keeps HEIF callbacks stable when an unrelated label changes", async () => {
  const next = asset("a", "heif");
  await render([next], true);
  const first = mock.heif.mock.calls.at(-1)![0];
  await render([{ ...next, rating: 3 }], true);
  const refreshed = mock.heif.mock.calls.at(-1)![0];
  expect(refreshed.onStatus).toBe(first.onStatus);
  expect(refreshed.onPresentationReady).toBe(first.onPresentationReady);
});

it.each(cases)("submits the displayed Full neighbors in order for $name", async (step) => {
  const { filter } = step;
  const files = filter ? step.files.filter(file => file?.includes(filter)) : step.files;
  const items = files.map(file => file ? asset(file, file.endsWith(".mp4") ? "video" : "jpeg") : undefined);
  await act(async () => root.render(<LoupePredecoder selection={step.current} activeIndex={files.indexOf(step.current)}
    getAsset={index => items[index]} backward={!!step.backward} count={2}
    ready={step.ready ?? true} displaySharpening />));
  for (const index of step.expected.keys()) await act(async () => pending[index].resolve());
  expect(mock.decode.mock.calls.map(([candidate]) => candidate.id)).toEqual(step.expected);
});

it("cancels the hidden burst member and starts it again after reversing the selection", async () => {
  const { files, burst, grid, steps } = reversal;
  const hidden = collapsedBurstPaths([burst], new Set());
  expect(files.filter(file => !hidden.has(file))).toEqual(grid);
  const items = files.map(file => asset(file));
  const select = async ({ current, backward }: typeof steps[number]) => {
    await act(async () => root.render(<LoupePredecoder key={String(backward)} selection={current} activeIndex={files.indexOf(current)}
      getAsset={index => items[index]} backward={backward} count={2} ready displaySharpening />));
  };
  const submitted = () => mock.decode.mock.calls.map(([candidate]) => candidate.id);
  await select(steps[0]);
  const first = steps[0].expected[0];
  expect(submitted()).toEqual([first]);
  await select(steps[1]);
  expect(pending[0].signal.aborted).toBe(true);
  await act(async () => pending[0].resolve());
  expect(submitted()).toEqual([first, steps[1].expected[0]]);
  expect(pending[1].signal.aborted).toBe(false);
  await act(async () => pending[1].resolve());
  expect(submitted()).toEqual([first, ...steps[1].expected]);
});

it("keeps the second neighbor when it becomes first on a ready forward step", async () => {
  const items = ["a", "b", "c", "d"].map(id => asset(id));
  const select = async (index: number, ready = true, scope = "folder") => {
    await act(async () => root.render(<LoupePredecoder key={scope} selection={items[index].id}
      activeIndex={index} getAsset={i => items[i]} backward={false} count={2} ready={ready} displaySharpening />));
  };
  const submitted = () => mock.decode.mock.calls.map(([candidate]) => candidate.id);
  await select(0);
  await act(async () => pending[0].resolve());
  expect(submitted()).toEqual(["b", "c"]);
  await select(1);
  expect(pending[1].signal.aborted).toBe(false);
  expect(submitted()).toEqual(["b", "c"]);
  await act(async () => pending[1].resolve());
  expect(submitted()).toEqual(["b", "c", "d"]);
  await select(2, false);
  expect(pending[2].signal.aborted).toBe(true);
  await select(2);
  expect(submitted()).toEqual(["b", "c", "d", "d"]);
  await select(2, true, "cleared");
  expect(pending[3].signal.aborted).toBe(true);
  expect(pending[4].signal.aborted).toBe(false);
  await select(0);
  expect(submitted().at(-1)).toBe("b");
});

it("hands off a pending file through a cache-hit readiness update in the same commit cycle", async () => {
  const items = ["a", "b", "c"].map(id => asset(id));
  function Viewer({ index }: { index: number }) {
    const [ready, setReady] = useState(index);
    useLayoutEffect(() => setReady(index), [index]);
    return <LoupePredecoder selection={items[index].id} activeIndex={index}
      getAsset={i => items[i]} backward={false} count={2} ready={ready === index} displaySharpening />;
  }
  await act(async () => root.render(<Viewer index={0} />));
  await act(async () => pending[0].resolve());
  await act(async () => root.render(<Viewer index={1} />));
  expect(mock.decode.mock.calls.map(([candidate]) => candidate.id)).toEqual(["b", "c"]);
  expect(pending[1].signal.aborted).toBe(false);
});

it("reissues a native request tied to the previous selection even when the neighbor matches", async () => {
  const items = ["a", "b", "c"].map(id => asset(id));
  const select = async (index: number) => act(async () => root.render(
    <LoupePredecoder selection={items[index].id} activeIndex={index}
      getAsset={i => items[i]} backward={false} count={2} ready displaySharpening />,
  ));
  mock.reusable.mockReturnValue(false);
  await select(0);
  await act(async () => pending[0].resolve());
  await select(1);
  expect(mock.decode.mock.calls.map(([candidate]) => candidate.id)).toEqual(["b", "c", "c"]);
  expect(pending[1].signal.aborted).toBe(true);
  await act(async () => pending[1].resolve());
  expect(pending[2].signal.aborted).toBe(false);
});
