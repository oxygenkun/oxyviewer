// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { clampPan } from "@/lib/preview/loupe";
import { listenLoupeInput } from "@/lib/preview/loupeInput";
import { checkLoupePan } from "./loupePanProbe";

it.each([0, 3])("checks opposite corners and a centered return with %i px of drift", async drift => {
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
  stage.getBoundingClientRect = () => bounds;
  render.getBoundingClientRect = () => new DOMRect(
    500 - fit.width * zoom / 2 + offset.x, 310 - fit.height * zoom / 2 + offset.y,
    fit.width * zoom, fit.height * zoom,
  );
  const stop = listenLoupeInput(stage, () => ({ loupeWheelZoom: false, loupeZoomSensitivity: 100 }),
    () => { throw new Error("Scroll changed zoom"); }, delta => {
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
  const clock = vi.spyOn(performance, "now").mockImplementation(() => frames * 100);
  vi.stubGlobal("requestAnimationFrame", (next: FrameRequestCallback) => next(++frames * 100));
  try {
    const run = checkLoupePan(render, stage, 1, new AbortController().signal);
    if (drift) {
      await expect(run).rejects.toThrow("Wrong corner");
      expect(keys).toEqual([]);
    } else {
      await run;
      expect(frames).toBe(5);
      expect(keys).toEqual(["0", "1"]);
    }
  } finally {
    stop();
    window.removeEventListener("keydown", press);
    stage.remove();
    clock.mockRestore();
    vi.unstubAllGlobals();
  }
});
