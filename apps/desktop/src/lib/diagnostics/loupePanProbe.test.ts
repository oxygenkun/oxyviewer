// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { clampPan } from "@/lib/preview/loupe";
import { listenLoupeInput } from "@/lib/preview/loupeInput";
import { checkLoupePan } from "./loupePanProbe";
import { activatePerfProbe, onPerfMark } from "./perfProbe";

it.each([0, 3])("checks opposite corners and a centered return with %i px of drift", async drift => {
  activatePerfProbe();
  const stage = document.createElement("div");
  const render = document.createElement("div");
  stage.append(render);
  document.body.append(stage);
  render.dataset.assetId = "one";
  render.dataset.fullReady = "true";
  const bounds = new DOMRect(100, 10, 800, 600);
  const fit = { width: 720, height: 480 };
  let zoom = 4;
  let offset = { x: 0, y: 0 };
  let frames = 0;
  let time = 0;
  stage.getBoundingClientRect = () => bounds;
  render.getBoundingClientRect = () => new DOMRect(
    500 - fit.width * zoom / 2 + offset.x, 310 - fit.height * zoom / 2 + offset.y,
    fit.width * zoom, fit.height * zoom,
  );
  const stop = listenLoupeInput(stage, () => ({ loupeWheelZoom: false, loupeZoomSensitivity: 100 }),
    () => { throw new Error("Scroll changed zoom"); }, delta => {
      time += 3;
      offset = clampPan({ x: offset.x + delta.x, y: offset.y + delta.y }, zoom, bounds, fit);
      offset.x += drift;
    });
  const keys: string[] = [];
  const press = (event: KeyboardEvent) => {
    event.preventDefault();
    keys.push(event.key);
    zoom = event.key === "0" ? 1 : 4;
  };
  window.addEventListener("keydown", press);
  const clock = vi.spyOn(performance, "now").mockImplementation(() => time);
  vi.stubGlobal("requestAnimationFrame", (next: FrameRequestCallback) => {
    time += 100;
    // Only the first pan requires a second callback before geometry is ready.
    render.dataset.fullReady = String(++frames > 1);
    next(time);
  });
  const steps: unknown[] = [];
  const stopMarks = onPerfMark(mark => steps.push(mark.detail));
  try {
    const run = checkLoupePan(render, stage, 1, new AbortController().signal);
    if (drift) {
      await expect(run).rejects.toThrow("Wrong corner");
      expect(keys).toEqual([]);
    } else {
      await run;
      expect(frames).toBe(6);
      expect(steps[0]).toMatchObject({ dispatchMs: 3, firstFrameMs: 103, frames: 2, elapsed: 203 });
      expect(steps[1]).toMatchObject({ dispatchMs: 3, firstFrameMs: 103, frames: 1, elapsed: 103 });
      expect(steps[4]).toMatchObject({ dispatchMs: 0, firstFrameMs: 100, frames: 1, elapsed: 100 });
      expect(keys).toEqual(["0", "1"]);
    }
  } finally {
    stopMarks();
    stop();
    window.removeEventListener("keydown", press);
    stage.remove();
    clock.mockRestore();
    vi.unstubAllGlobals();
  }
});
