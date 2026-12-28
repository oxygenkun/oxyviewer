// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import type { AssetSummary } from "@/types";
import { activatePerfProbe, onPerfMark } from "./perfProbe";
import { runEarlyZoomProbe } from "./loupeZoomProbe";

vi.mock("@/store", () => ({ useWorkspaceStore: {
  getState: () => ({ select: vi.fn() }), setState: vi.fn(),
} }));
vi.mock("@/lib/projection/imageProjection", () => ({ getImageProjection: () => undefined }));
vi.mock("@/lib/cache/browserImageCache", () => ({ getBrowserImageStats: () => ({ count: 0 }) }));

it.each([1, 3])("separates dispatch and the first callback from a response on frame %i", async (responseFrame) => {
  activatePerfProbe();
  const asset = { id: "one", path: "one.jpg", kind: "jpeg" } as AssetSummary;
  const render = document.createElement("div");
  render.className = "loupe__render";
  render.dataset.assetId = asset.id;
  render.innerHTML = '<img><span class="loupe__zoom-label">Fit</span>';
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
  const stop = onPerfMark(mark => {
    if (mark.name === "zoom:response") responses.push(mark.detail);
  });
  try {
    await runEarlyZoomProbe([asset], new AbortController().signal, "loupe-early");
    expect(responses).toEqual([{
      selection: 1, dispatchMs: 3, firstFrameMs: 83, frames: responseFrame,
      elapsed: 83 + 16 * (responseFrame - 1),
    }]);
    expect(frame).toBe(4);
  } finally {
    stop();
    vi.unstubAllGlobals();
    clock.mockRestore();
    window.removeEventListener("keydown", actual);
    render.remove();
  }
});
