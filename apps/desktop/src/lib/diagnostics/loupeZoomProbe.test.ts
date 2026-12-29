// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { activatePerfProbe, onPerfMark, zoomSelectionFor } from "./perfProbe";
import { centerTilesReady, loupeTileCoverage, trackLoupeTiles, visibleHeifLayer } from "./loupeTileCoverage";
import { runEarlyZoomProbe } from "./loupeZoomProbe";

const store = vi.hoisted(() => ({ select: vi.fn(), setState: vi.fn(), projection: vi.fn() }));
vi.mock("@/store", () => ({ useWorkspaceStore: {
  getState: () => ({ select: store.select }), setState: store.setState,
} }));
vi.mock("@/lib/projection/imageProjection", () => ({ getImageProjection: store.projection }));
vi.mock("@/lib/cache/browserImageCache", () => ({ getBrowserImageStats: () => ({ count: 0 }) }));

it("selects the fifth photo before reopening the loupe after video playback", async () => {
  activatePerfProbe();
  const photo = { id: "five", kind: "jpeg", name: "five.jpg" } as AssetSummary;
  store.select.mockClear().mockImplementationOnce(() => expect(zoomSelectionFor(photo)).toBe(5));
  store.setState.mockClear();
  // Stop at the first DOM check. The closed video is still active in grid view.
  await expect(runEarlyZoomProbe([photo], new AbortController().signal, "loupe-early", 4))
    .rejects.toThrow("Wrong zoom selection");
  expect(store.select).toHaveBeenCalledExactlyOnceWith("five");
  expect(zoomSelectionFor(photo)).toBeUndefined();
  const opened = store.setState.mock.calls.findIndex(([update]) => update.view === "loupe");
  expect(opened).toBeGreaterThanOrEqual(0);
  expect(store.select.mock.invocationCallOrder[0]).toBeLessThan(store.setState.mock.invocationCallOrder[opened]);
});

it.each([1, 3])("separates dispatch and the first callback from a response on frame %i", async (responseFrame) => {
  activatePerfProbe();
  const asset = { id: "one", path: "one.jpg", kind: "jpeg" } as AssetSummary;
  store.setState.mockImplementationOnce(() => expect(zoomSelectionFor(asset)).toBe(1));
  store.projection.mockReturnValueOnce({ status: "ready", validAt: 41, result: {
    renderLevel: "full", satisfaction: "satisfied", url: responseFrame === 1 ? "blob:current" : "blob:stale",
  } });
  const render = document.createElement("div");
  render.className = "loupe__render";
  render.dataset.assetId = asset.id;
  render.innerHTML = '<img src="blob:current"><span class="loupe__zoom-label">Fit</span>';
  document.body.append(render);
  Object.defineProperties(render.querySelector("img")!, {
    naturalWidth: { value: 640 }, naturalHeight: { value: 480 },
  });
  render.getBoundingClientRect = () => new DOMRect(0, 0, 640, 480);
  let time = 0;
  const clock = vi.spyOn(performance, "now").mockImplementation(() => time);
  const actual = (event: KeyboardEvent) => { event.preventDefault(); time += 3; };
  window.addEventListener("keydown", actual);
  let frame = 0;
  vi.stubGlobal("requestAnimationFrame", (next: FrameRequestCallback) => {
    time += ++frame === 1 ? 80 : 16;
    if (frame === responseFrame) render.querySelector("span")!.textContent = "100%";
    if (frame === 4) render.dataset.fullReady = "true";
    next(time);
  });
  const responses: unknown[] = [];
  const coverage: unknown[] = [];
  const stop = onPerfMark(mark => {
    if (mark.name === "zoom:select") expect(mark.detail?.tracksFullRequest).toBe(true);
    if (mark.name === "zoom:viewport") expect(mark.detail?.fullValidAt).toBe(responseFrame === 1 ? 41 : undefined);
    if (mark.name === "zoom:response") responses.push(mark.detail);
    if (mark.name === "zoom:focus" || mark.name === "zoom:visible") coverage.push([mark.name, mark.detail]);
  });
  try {
    await runEarlyZoomProbe([asset], new AbortController().signal, "loupe-early");
    expect(zoomSelectionFor(asset)).toBeUndefined();
    expect(responses).toEqual([{
      selection: 1, dispatchMs: 3, firstFrameMs: 83, frames: responseFrame,
      elapsed: 83 + 16 * (responseFrame - 1),
    }]);
    expect(frame).toBe(4);
    expect(coverage).toEqual(["zoom:focus", "zoom:visible"].map(name => [
      name, { selection: 1, elapsed: 131, source: "full" },
    ]));
  } finally {
    stop();
    vi.unstubAllGlobals();
    clock.mockRestore();
    window.removeEventListener("keydown", actual);
    render.remove();
  }
});

it("does not count hidden retained HEIF pixels as a displayed image", () => {
  const render = document.createElement("div");
  render.innerHTML = '<canvas class="loupe__heif-canvas" style="visibility:hidden"></canvas>'
    + '<img class="loupe__heif-canvas" style="visibility:hidden">';
  const image = render.querySelector("img")!;
  Object.defineProperty(image, "naturalWidth", { value: 6000 });
  expect(visibleHeifLayer(render)).toBeUndefined();
  image.style.visibility = "visible";
  expect(visibleHeifLayer(render)).toBe(image);
});

it("checks the clipped tile area in native coordinates before Actual", () => {
  const stage = document.createElement("div");
  stage.getBoundingClientRect = () => new DOMRect(138, 148, 256, 256);
  const render = document.createElement("div");
  render.innerHTML = '<canvas class="loupe__heif-canvas" width="1024" height="1024"></canvas>';
  const canvas = render.querySelector("canvas")!;
  canvas.getBoundingClientRect = () => new DOMRect(10, 20, 512, 512);
  const draw = trackLoupeTiles(canvas, 1);
  draw({ x: 0, y: 256, width: 256, height: 512 }, 1);
  expect(visibleHeifLayer(render, stage)).toBeUndefined();
  draw({ x: 256, y: 256, width: 1, height: 512 }, 2);
  expect(visibleHeifLayer(render, stage)).toBe(canvas);
  trackLoupeTiles(canvas, 2);
  expect(visibleHeifLayer(render, stage)).toBeUndefined();
});

it("requires distinct drawn pixels at Actual, including the last strip at the edge", () => {
  const stage = document.createElement("div");
  stage.getBoundingClientRect = () => new DOMRect(10, 20, 512, 512);
  const canvas = document.createElement("canvas");
  canvas.width = canvas.height = 1024;
  const draw = trackLoupeTiles(canvas, 7);
  vi.stubGlobal("devicePixelRatio", 2);
  try {
    draw({ x: 448, y: 448, width: 128, height: 128 }, 0);
    canvas.style.visibility = "hidden";
    expect(centerTilesReady(canvas)).toBe(false);
    canvas.style.visibility = "visible";
    canvas.getBoundingClientRect = stage.getBoundingClientRect;
    expect(centerTilesReady(canvas)).toBe(true);
    expect(loupeTileCoverage(canvas, stage)).toBeUndefined();
    canvas.getBoundingClientRect = () => new DOMRect(-246, -236, 1024, 1024);
    expect(loupeTileCoverage(canvas, stage)).toEqual({ generation: 7, focusAt: 0, visibleAt: undefined });
    draw({ x: 256, y: 256, width: 511, height: 512 }, 4);
    expect(loupeTileCoverage(canvas, stage)).toEqual({ generation: 7, focusAt: 0, visibleAt: undefined });
    draw({ x: 767, y: 256, width: 1, height: 512 }, 8);
    expect(loupeTileCoverage(canvas, stage)).toEqual({ generation: 7, focusAt: 0, visibleAt: 8 });
    // A new session resets coverage even if a late callback retained the old recorder.
    trackLoupeTiles(canvas, 8);
    draw({ x: 0, y: 0, width: 1024, height: 1024 }, 9);
    expect(loupeTileCoverage(canvas, stage)).toBeUndefined();
  } finally {
    vi.unstubAllGlobals();
  }
});

it.each(["none", "base", "thumbnail"])("ignores an offscreen HEIF tile and counts underlying pixels (%s)", async underlay => {
  activatePerfProbe();
  const asset = { id: "one", path: "one.hif", kind: "heif" } as AssetSummary;
  const stage = document.createElement("div");
  stage.className = "loupe__stage";
  stage.innerHTML = `<div class="loupe__render" data-asset-id="one">
    <canvas class="loupe__heif-canvas" width="64" height="64"></canvas>
    <canvas class="loupe__heif-canvas" width="1536" height="1536" style="visibility:hidden"></canvas>
    <span class="loupe__zoom-label">100%</span></div>`;
  document.body.append(stage);
  const render = stage.querySelector<HTMLElement>(".loupe__render")!;
  const [base, canvas] = stage.querySelectorAll("canvas");
  if (underlay !== "base") base.remove();
  if (underlay === "thumbnail") {
    const thumbnail = document.createElement("img");
    Object.defineProperty(thumbnail, "naturalWidth", { value: 128 });
    render.prepend(thumbnail);
  }
  const draw = trackLoupeTiles(canvas, 7);
  stage.getBoundingClientRect = () => new DOMRect(368, 568, 800, 400);
  render.getBoundingClientRect = canvas.getBoundingClientRect = () => new DOMRect(0, 0, 1536, 1536);
  const actual = (event: KeyboardEvent) => event.preventDefault();
  window.addEventListener("keydown", actual);
  let frame = 0;
  vi.stubGlobal("requestAnimationFrame", (next: FrameRequestCallback) => {
    frame++;
    if (frame === 1) {
      canvas.style.visibility = "visible";
      draw({ x: 512, y: 1024, width: 512, height: 512 }, 1);
    }
    if (frame === 2) draw({ x: 0, y: 512, width: 512, height: 512 }, 3);
    if (frame === 3) draw({ x: 512, y: 512, width: 512, height: 512 }, 5);
    if (frame === 4) draw({ x: 1024, y: 512, width: 512, height: 512 }, 9);
    if (frame === 5) render.dataset.fullReady = "true";
    next(frame);
  });
  const marks: unknown[] = [];
  const stop = onPerfMark(({ name, detail }) => {
    if (name === "zoom:select") expect(detail).not.toHaveProperty("tracksFullRequest");
    if (name === "zoom:focus") expect(detail).toMatchObject({ generation: 7, drawnAt: 5 });
    if (name === "zoom:visible") expect(detail).toMatchObject({ generation: 7, drawnAt: 9 });
    if (name === "zoom:input") expect(detail).toMatchObject({ base: underlay !== "none", focusReady: false, fullReady: false });
    if (name.startsWith("zoom:")) marks.push([name, frame]);
  });
  try {
    await runEarlyZoomProbe([asset], new AbortController().signal, "loupe-early");
    expect(marks).toEqual([
      ["zoom:select", 0], ["zoom:input", 0], ["zoom:response", underlay === "none" ? 2 : 1],
      ["zoom:focus", 3], ["zoom:visible", 4], ["zoom:viewport", 5],
    ]);
  } finally {
    stop();
    vi.unstubAllGlobals();
    window.removeEventListener("keydown", actual);
    stage.remove();
  }
});
