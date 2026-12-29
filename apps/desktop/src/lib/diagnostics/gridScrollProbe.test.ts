// @vitest-environment jsdom
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { runGridScrollProbe } from "./gridScrollProbe";
import { perfMark } from "./perfProbe";

vi.mock("./perfProbe", () => ({ perfMark: vi.fn() }));
vi.mock("@/store", () => ({ useWorkspaceStore: { setState: vi.fn() } }));

beforeEach(() => {
  vi.useFakeTimers();
  vi.mocked(perfMark).mockClear();
  document.body.innerHTML = `<div class="asset-scroll">
    <button class="asset-card"><span class="asset-card__name">a.hif</span>
      <div class="thumbnail"><img class="thumbnail__pending-image"></div>
    </button>
  </div>`;
  const scroller = document.querySelector<HTMLElement>(".asset-scroll")!;
  Object.defineProperties(scroller, {
    clientHeight: { value: 600 },
    scrollHeight: { value: 6000 },
  });
  scroller.getBoundingClientRect = () => ({ top: 0, bottom: 600 }) as DOMRect;
  const card = document.querySelector<HTMLElement>(".asset-card")!;
  card.getBoundingClientRect = () => ({ top: 0, bottom: 200 }) as DOMRect;
  const image = document.querySelector("img")!;
  Object.defineProperties(image, { complete: { value: true }, naturalWidth: { value: 160 } });
});

afterEach(() => {
  vi.useRealTimers();
  document.body.innerHTML = "";
});

it("waits for the displayed image instead of counting a decoded but pending image", async () => {
  const controller = new AbortController();
  const run = runGridScrollProbe(controller.signal);
  await vi.advanceTimersByTimeAsync(1600);
  expect(vi.mocked(perfMark).mock.calls.some(([name]) => name === "grid-scroll:stopped")).toBe(true);
  expect(vi.mocked(perfMark).mock.calls.some(([name]) => name === "grid-scroll:ready")).toBe(false);
  const displayed = document.querySelector("img")!;
  displayed.className = "";
  const content = document.createElement("div");
  content.className = "thumbnail__content";
  displayed.parentElement!.append(content);
  content.append(displayed);
  await vi.runAllTimersAsync();
  await run;
  const ready = vi.mocked(perfMark).mock.calls.filter(([name]) => name === "grid-scroll:ready");
  expect(ready).toHaveLength(3);
  expect(ready[0][1]).toMatchObject({ count: 1, assets: ["a.hif"] });
});

function addFolder() {
  const folder = document.createElement("button");
  folder.className = "asset-card tag-folder-card";
  folder.innerHTML = '<span class="tag-folder-card__icon"></span><span class="asset-card__name">folder</span>';
  folder.getBoundingClientRect = () => ({ top: 0, bottom: 200 }) as DOMRect;
  document.querySelector(".asset-scroll")!.prepend(folder);
}

it("waits only for the photo in a mixed viewport and excludes folders from image counts", async () => {
  addFolder();
  const run = runGridScrollProbe(new AbortController().signal);
  await vi.advanceTimersByTimeAsync(1600);
  expect(perfMark).toHaveBeenCalledWith("grid-scroll:moving", expect.objectContaining({
    count: 1, displayed: 0, folders: 1,
  }));
  expect(perfMark).not.toHaveBeenCalledWith("grid-scroll:ready", expect.anything());
  document.querySelector("img")!.className = "";
  await Promise.all([run, vi.runAllTimersAsync()]);
  const ready = vi.mocked(perfMark).mock.calls.filter(([name]) => name === "grid-scroll:ready");
  expect(ready).toHaveLength(3);
  expect(ready[0][1]).toMatchObject({ count: 1, folders: 1, assets: ["a.hif"], firstReadyMs: expect.any(Number) });
});

it("accepts a folder-only viewport after placeholders clear but never an empty grid", async () => {
  document.querySelector(".asset-card")!.remove();
  const run = runGridScrollProbe(new AbortController().signal);
  await vi.advanceTimersByTimeAsync(1200);
  expect(perfMark).not.toHaveBeenCalledWith("grid-scroll:ready", expect.anything());
  addFolder();
  const placeholder = document.createElement("div");
  placeholder.className = "asset-card-placeholder";
  document.querySelector(".asset-scroll")!.append(placeholder);
  await vi.advanceTimersByTimeAsync(100);
  expect(perfMark).not.toHaveBeenCalledWith("grid-scroll:ready", expect.anything());
  placeholder.remove();
  await Promise.all([run, vi.runAllTimersAsync()]);
  expect(perfMark).toHaveBeenCalledWith("grid-scroll:ready", expect.objectContaining({
    phase: 0, count: 0, folders: 1, assets: [], firstReadyMs: null,
  }));
});

it("cancels a pending scroll without leaving timers or reporting completion", async () => {
  const controller = new AbortController();
  const run = runGridScrollProbe(controller.signal);
  const rejection = expect(run).rejects.toThrow();
  controller.abort();
  await rejection;
  expect(vi.getTimerCount()).toBe(0);
  expect(perfMark).not.toHaveBeenCalledWith("resource:stress-complete", expect.anything());
});

it.each([false, true])("samples the applied offset after the wait on the active axis (horizontal=%s)", async horizontal => {
  const scroller = document.querySelector<HTMLElement>(".asset-scroll")!;
  scroller.querySelector("img")!.className = "";
  if (horizontal) {
    scroller.className = "filmstrip";
    scroller.querySelector("button")!.setAttribute("data-filmstrip-asset-id", "1");
    Object.defineProperties(scroller, { clientWidth: { value: 321 }, scrollWidth: { value: 3521 } });
    scroller.getBoundingClientRect = () => ({ left: 0, right: 321 }) as DOMRect;
    scroller.querySelector("button")!.getBoundingClientRect = () => ({ left: 0, right: 100 }) as DOMRect;
  }
  let position = 13;
  Object.defineProperty(scroller, horizontal ? "scrollLeft" : "scrollTop", {
    get: () => position,
    set: (target: number) => queueMicrotask(() => { position = Math.round(target); }),
  });
  const run = runGridScrollProbe(new AbortController().signal, horizontal);
  await vi.runAllTimersAsync();
  await run;
  const prefix = horizontal ? "filmstrip-scroll" : "grid-scroll";
  const viewportSize = horizontal ? 321 : 600;
  const details = (event: string) => vi.mocked(perfMark).mock.calls
    .filter(([name]) => name === `${prefix}:${event}`).map(([, detail]) => detail);
  const steps = details("step");
  expect(steps).toHaveLength(96);
  expect(details("start")[0]).toMatchObject({ phase: 0, scrollOffset: 13, viewportSize });
  expect(steps[0]).toEqual({ phase: 0, step: 1, scrollOffset: horizontal ? 58 : 89, viewportSize });
  expect(steps[63]).toEqual({ phase: 1, step: 32, scrollOffset: horizontal ? 3200 : 5400, viewportSize });
  expect(details("moving")).toHaveLength(12);
  expect(details("ready")).toHaveLength(3);
});
