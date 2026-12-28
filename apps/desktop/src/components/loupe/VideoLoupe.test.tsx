// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { useWorkspaceStore } from "@/store";
import { VideoLoupe } from "./VideoLoupe";
import { closeVideo, updateVideo, listVideoLuts, importVideoLut } from "@/lib/api";
import type { VideoState } from "@/generated/contracts";

vi.mock("@/lib/api", () => ({ listVideoLuts: vi.fn(), importVideoLut: vi.fn(), updateVideo: vi.fn(), closeVideo: vi.fn() }));

const ended: VideoState = {
  lut: { revision: 0, applied: null, requestedId: null, pending: false, issue: null },
  name: "local.mkv", width: 3840, height: 2160,
  positionMs: 4900, durationMs: 5000, hardware: true, hdr: true,
  speed: "1", muted: true, paused: true, ended: true,
  audio: { level: 100, muted: true },
};
let root: Root;
let container: HTMLDivElement;
const back = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
  useWorkspaceStore.setState({ videoControlsAutoHide: true, videoControlsOpacity: 80 });
  vi.useFakeTimers();
  vi.stubGlobal("IS_REACT_ACT_ENVIRONMENT", true);
  vi.stubGlobal("ResizeObserver", class { observe() {} disconnect() {} });
  vi.mocked(updateVideo).mockResolvedValue(ended);
  vi.mocked(closeVideo).mockResolvedValue();
  container = document.createElement("div");
  document.body.append(container);
  root = createRoot(container);
});
afterEach(async () => {
  await act(async () => root.unmount());
  container.remove();
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("attaches once, polls state only, and seeks before replay", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  expect(updateVideo).toHaveBeenCalledWith(7, undefined, [0, window.innerHeight, 0, 0], [0, 0, 0, 0], 80);
  expect(container.textContent).toContain("3840 × 2160");
  expect(container.textContent).toContain("HDR → SDR");
  expect(container.querySelector("video,canvas,img")).toBeNull();
  await act(async () => { await vi.advanceTimersByTimeAsync(100); });
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, undefined, undefined, undefined);
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="videoReplay"]')!.click());
  expect(vi.mocked(updateVideo).mock.calls.slice(-2)).toEqual([[7, { seek: 0 }], [7, { pause: false }]]);
  window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" }));
  expect(back).toHaveBeenCalledOnce();
});

it("stops polling a failed session and retains a way back", async () => {
  vi.mocked(updateVideo).mockRejectedValueOnce(Error("decode failed"));
  await act(async () => root.render(<VideoLoupe videoId={12} t={key => key} onBack={back} />));
  await act(async () => { await vi.advanceTimersByTimeAsync(500); });
  expect(closeVideo).toHaveBeenCalledWith(12);
  expect(updateVideo).toHaveBeenCalledOnce();
  expect(container.querySelector('[role="alert"]')?.textContent).toContain("decode failed");
  container.querySelector<HTMLButtonElement>('[aria-label="videoBack"]')!.click();
  expect(back).toHaveBeenCalledOnce();
});

it("keeps the released seek target when a pre-drag poll finishes late", async () => {
  const playing = { ...ended, positionMs: 500, paused: false, ended: false };
  let resolvePoll!: (value: VideoState) => void;
  const poll = new Promise<VideoState>(resolve => { resolvePoll = resolve; });
  vi.mocked(updateVideo).mockResolvedValueOnce(playing).mockReturnValueOnce(poll)
    .mockResolvedValue({ ...playing, positionMs: 3100 });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  await act(async () => { await vi.advanceTimersByTimeAsync(100); });
  const slider = container.querySelector<HTMLInputElement>('[aria-label="videoSeek"]')!;
  await act(async () => { slider.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 9 })); });
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, "3000");
    slider.dispatchEvent(new Event("input", { bubbles: true }));
  });
  await act(async () => { window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 8 })); });
  expect(updateVideo).toHaveBeenCalledTimes(2);
  await act(async () => { window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 9 })); });
  expect(updateVideo).toHaveBeenLastCalledWith(7, { seek: 3000 });
  expect(slider.value).toBe("3000");
  await act(async () => resolvePoll(playing));
  expect(slider.value).toBe("3000");
  await act(async () => { await vi.advanceTimersByTimeAsync(100); });
  expect(slider.value).toBe("3100");
});

it("previews and commits the same millisecond on a long timeline", async () => {
  vi.mocked(updateVideo).mockResolvedValue({ ...ended, durationMs: 7_200_000 });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const slider = container.querySelector<HTMLInputElement>(".video-seek")!;
  expect(slider.max).toBe("7199999");
  expect(slider.step).toBe("1");
  expect(slider.value).toBe(slider.max);
  await act(async () => { slider.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 2 })); });
  await act(async () => changeRange(slider, 3_601_007));
  expect(slider.getAttribute("aria-valuetext")).toBe("1:00:01.007");
  expect(container.querySelector("time")?.textContent).toContain("1:00:01.007");
  expect(updateVideo).toHaveBeenCalledOnce();
  await act(async () => { window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 2 })); });
  expect(updateVideo).toHaveBeenLastCalledWith(7, { seek: 3_601_007 });
  expect(slider.getAttribute("aria-valuetext")).toBe("1:00:01");
});

it("cancels a pointer gesture without swallowing the next keyboard seek", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const slider = container.querySelector<HTMLInputElement>('[aria-label="videoSeek"]')!;
  await act(async () => { slider.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true })); });
  await act(async () => { window.dispatchEvent(new PointerEvent("pointercancel")); });
  expect(updateVideo).toHaveBeenCalledTimes(1);
  await act(async () => {
    Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, "2000");
    slider.dispatchEvent(new Event("input", { bubbles: true }));
  });
  expect(updateVideo).toHaveBeenLastCalledWith(7, { seek: 2000 });
});

function changeRange(slider: HTMLInputElement, value: number) {
  Object.getOwnPropertyDescriptor(HTMLInputElement.prototype, "value")!.set!.call(slider, String(value));
  slider.dispatchEvent(new Event("input", { bubbles: true }));
}

it("changes speed without seeking or resuming, and resets for a new video", async () => {
  const render = (id: number) => act(async () => root.render(<VideoLoupe key={id} videoId={id} t={key => key} onBack={back} />));
  const trigger = () => container.querySelector<HTMLButtonElement>(".video-speed-trigger")!;
  await render(7);
  expect(trigger().textContent).toBe("1×");
  await act(async () => trigger().click());
  const choices = container.querySelectorAll<HTMLButtonElement>(".video-speeds button");
  expect(Array.from(choices, b => b.textContent)).toEqual(["0.3×", "0.5×", "0.7×", "1×", "1.5×", "2×", "4×"]);
  expect(document.activeElement).toBe(choices[3]);
  await idle(6000);
  expect(container.querySelector("footer")?.dataset.visible).toBe("true");
  await act(async () => choices[2].click());
  expect(document.activeElement).toBe(trigger());
  expect(trigger().getAttribute("aria-expanded")).toBe("false");
  await idle(200);
  expect(trigger().textContent).toBe("0.7×");
  expect(vi.mocked(updateVideo).mock.calls.filter(([, action]) => action)).toEqual([[7, { speed: "0.7" }]]);
  await act(async () => trigger().click());
  expect(document.activeElement?.textContent).toBe("0.7×");
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
  expect(back).not.toHaveBeenCalled();
  expect(document.activeElement).toBe(trigger());
  await render(8);
  expect(trigger().textContent).toBe("1×");
});

it("sends volume and mute together and restores the level with the button or M", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const slider = container.querySelector<HTMLInputElement>('[aria-label="videoVolume"]')!;
  expect(slider.value).toBe("0");
  await act(async () => changeRange(slider, 35));
  expect(updateVideo).toHaveBeenLastCalledWith(7, { audio: { level: 35, muted: false } });
  expect(slider.getAttribute("aria-valuetext")).toBe("35%");
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="videoMute"]')!.click());
  expect(updateVideo).toHaveBeenLastCalledWith(7, { audio: { level: 35, muted: true } });
  expect(slider.value).toBe("0");
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyM" })); });
  expect(updateVideo).toHaveBeenLastCalledWith(7, { audio: { level: 35, muted: false } });
  expect(slider.value).toBe("35");
  await act(async () => changeRange(slider, 0));
  expect(updateVideo).toHaveBeenLastCalledWith(7, { audio: { level: 35, muted: true } });
  await act(async () => container.querySelector<HTMLButtonElement>('[aria-label="videoUnmute"]')!.click());
  expect(slider.value).toBe("35");
});

it("uses the saved level on new clips even when decoder mute status lags", async () => {
  vi.mocked(updateVideo).mockResolvedValue({ ...ended, audio: { level: 24, muted: false } });
  await act(async () => root.render(<VideoLoupe key={7} videoId={7} t={key => key} onBack={back} />));
  const slider = () => container.querySelector<HTMLInputElement>('[aria-label="videoVolume"]')!;
  expect(slider().value).toBe("24");
  expect(updateVideo).toHaveBeenCalledOnce();
  await act(async () => changeRange(slider(), 0));
  await idle(200);
  expect(slider().value).toBe("0");
  vi.mocked(updateVideo).mockResolvedValue({ ...ended, audio: { level: 24, muted: true } });
  await act(async () => root.render(<VideoLoupe key={8} videoId={8} t={key => key} onBack={back} />));
  expect(slider().value).toBe("0");
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { code: "KeyM" })); });
  expect(updateVideo).toHaveBeenLastCalledWith(8, { audio: { level: 24, muted: false } });
  expect(slider().value).toBe("24");
});

it("coalesces rapid drag updates while waiting for the native volume change", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const slider = container.querySelector<HTMLInputElement>('[aria-label="videoVolume"]')!;
  let accept!: (value: VideoState) => void;
  vi.mocked(updateVideo).mockReturnValueOnce(new Promise(resolve => { accept = resolve; }));
  await act(async () => {
    changeRange(slider, 10);
    changeRange(slider, 20);
    changeRange(slider, 60);
  });
  expect(slider.value).toBe("60");
  expect(updateVideo).toHaveBeenCalledTimes(2);
  await act(async () => accept(ended));
  expect(vi.mocked(updateVideo).mock.calls.slice(1)).toEqual([
    [7, { audio: { level: 10, muted: false } }], [7, { audio: { level: 60, muted: false } }],
  ]);
});

it("uses a single gallery stage and keeps transport actions available after a pause", async () => {
  const step = vi.fn();
  vi.mocked(updateVideo).mockResolvedValue({ ...ended, ended: false, durationMs: 3601000 });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back}
    onStep={step} canGoNext canGoBack={false} />));
  expect(container.querySelector("header")).toBeNull();
  expect(container.querySelector("time")?.textContent).toContain("1:00:01");
  await act(async () => container.querySelector<HTMLElement>(".loupe__stage")!.click());
  expect(updateVideo).toHaveBeenLastCalledWith(7, { pause: false });
  expect(container.querySelector<HTMLButtonElement>('[aria-label="videoPrevious"]')?.disabled).toBe(true);
  container.querySelector<HTMLButtonElement>('[aria-label="videoNext"]')!.click();
  expect(step).toHaveBeenCalledWith(1);
});

async function idle(ms: number) {
  await act(async () => { await vi.advanceTimersByTimeAsync(ms); });
}

it("hides only the toolbar after idle and reveals it without resizing or seeking", async () => {
  vi.spyOn(Element.prototype, "getBoundingClientRect").mockImplementation(function (this: Element) {
    return this.matches("footer") ? new DOMRect(52, 370, 616, 78) : new DOMRect(40, 100, 640, 360);
  });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const stage = container.querySelector(".loupe__stage")!;
  const controls = container.querySelector("footer")!;
  const rect = [40, window.innerHeight - 460, 640, 360];
  const move = () => act(async () => { stage.dispatchEvent(new PointerEvent("pointermove", { bubbles: true })); });
  expect(updateVideo).toHaveBeenCalledWith(7, undefined, rect, [12, 270, 616, 78], 80);
  await idle(4900);
  await move();
  await idle(4900);
  expect(controls.dataset.visible).toBe("true");
  await idle(100);
  expect(controls.dataset.visible).toBe("false");
  expect(controls.style.opacity).toBe("0");
  await idle(200);
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, rect, undefined, undefined);
  await move();
  expect(controls.dataset.visible).toBe("true");
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, rect, [12, 270, 616, 78], 80);
  expect(vi.mocked(updateVideo).mock.calls.every(([, action]) => !action)).toBe(true);
});

it("fades on leaving the bar, then wakes at the selected opacity", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const bar = container.querySelector("footer")!;
  const stage = container.querySelector(".loupe__stage")!;
  expect(bar.style.opacity).toBe("0.8");
  const leave = () => act(async () => {
    bar.dispatchEvent(new PointerEvent("pointerout", { bubbles: true, relatedTarget: stage }));
    stage.dispatchEvent(new PointerEvent("pointermove", { bubbles: true }));
  });
  await leave();
  expect(bar.dataset.visible).toBe("false");
  expect(bar.style.transitionDuration).toBe("200ms");
  await idle(210);
  await act(async () => useWorkspaceStore.setState({ videoControlsOpacity: 63 }));
  await act(async () => { stage.dispatchEvent(new PointerEvent("pointermove", { bubbles: true })); });
  expect(bar.style.opacity).toBe("0.63");
  await act(async () => useWorkspaceStore.setState({ videoControlsAutoHide: false }));
  await leave();
  await idle(6000);
  expect(bar.dataset.visible).toBe("true");
});

it("lets the macOS video mask blend the controls once and start fading immediately", async () => {
  vi.spyOn(navigator, "platform", "get").mockReturnValue("MacIntel");
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const bar = container.querySelector("footer")!;
  expect(bar.style.opacity).toBe("1");
  await act(async () => useWorkspaceStore.setState({ videoControlsOpacity: 46 }));
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, expect.any(Array), expect.any(Array), 46);
  await idle(5000);
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, expect.any(Array), undefined, undefined);
});

it("keeps controls available during drags, keyboard focus and when auto-hide is disabled", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const controls = container.querySelector("footer")!;
  const volume = controls.querySelector<HTMLInputElement>('[aria-label="videoVolume"]')!;
  await act(async () => { volume.dispatchEvent(new PointerEvent("pointerdown", { bubbles: true, pointerId: 3 })); });
  await idle(6000);
  expect(controls.dataset.visible).toBe("true");
  await act(async () => { window.dispatchEvent(new PointerEvent("pointerup", { pointerId: 3 })); });
  await idle(5000);
  expect(controls.dataset.visible).toBe("false");
  await act(async () => volume.focus());
  await idle(6000);
  expect(controls.dataset.visible).toBe("true");
  await act(async () => volume.blur());
  await idle(5000);
  expect(controls.dataset.visible).toBe("false");
  await act(async () => useWorkspaceStore.setState({ videoControlsAutoHide: false }));
  await idle(5000);
  expect(controls.dataset.visible).toBe("true");
  await act(async () => useWorkspaceStore.setState({ videoControlsAutoHide: true }));
  await idle(5000);
  expect(controls.dataset.visible).toBe("false");
});

it("imports by filename into one list, replaces the selection and clears with None", async () => {
  const one = { id: "a", fileName: "SLog3_709.cube" };
  const two = { id: "b", fileName: "海边 01.CUBE" };
  vi.mocked(listVideoLuts).mockResolvedValueOnce([one]).mockResolvedValue([one, two]);
  vi.mocked(importVideoLut).mockResolvedValue(two);
  let lut = ended.lut;
  vi.mocked(updateVideo).mockImplementation(async (_, action) => {
    if (action && "setLut" in action) {
      lut = { ...lut, revision: lut.revision + 1, requestedId: action.setLut, pending: true };
    }
    return { ...ended, lut };
  });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  const trigger = container.querySelector<HTMLButtonElement>(".video-lut-trigger")!;
  await act(async () => trigger.click());
  expect(container.querySelectorAll('[role=radiogroup]')).toHaveLength(1);
  await act(async () => { await vi.advanceTimersByTimeAsync(6000); });
  expect(container.querySelector("footer")?.dataset.visible).toBe("true");
  await act(async () => container.querySelector<HTMLButtonElement>(".video-luts__bar button")!.click());
  expect(updateVideo).toHaveBeenCalledWith(7, { setLut: "b" });
  const rows = container.querySelectorAll<HTMLLabelElement>(".video-luts label");
  expect(Array.from(rows, row => row.textContent)).toEqual(["None", one.fileName, two.fileName]);
  await act(async () => rows[1].click());
  expect(updateVideo).toHaveBeenCalledWith(7, { setLut: "a" });
  await act(async () => rows[0].click());
  expect(updateVideo).toHaveBeenCalledWith(7, { setLut: null });
  await act(async () => { window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape" })); });
  expect(document.activeElement).toBe(trigger);
  expect(back).not.toHaveBeenCalled();
  expect(closeVideo).not.toHaveBeenCalled();
});

it("does not apply a late picker result to the next clip or close on LUT errors", async () => {
  let resolve!: (entry: { id: string; fileName: string }) => void;
  vi.mocked(listVideoLuts).mockResolvedValue([]);
  vi.mocked(importVideoLut).mockRejectedValueOnce(Error("Invalid cube")).mockReturnValueOnce(new Promise(done => { resolve = done; }));
  await act(async () => root.render(<VideoLoupe key={7} videoId={7} t={key => key} onBack={back} />));
  await act(async () => container.querySelector<HTMLButtonElement>(".video-lut-trigger")!.click());
  const pick = container.querySelector<HTMLButtonElement>(".video-luts__bar button")!;
  await act(async () => pick.click());
  expect(container.querySelector('[role="alert"]')?.textContent).toContain("Invalid cube");
  await act(async () => pick.click());
  await act(async () => root.render(<VideoLoupe key={8} videoId={8} t={key => key} onBack={back} />));
  await act(async () => resolve({ id: "a", fileName: "Late.cube" }));
  expect(vi.mocked(updateVideo).mock.calls.every(([, action]) => !action)).toBe(true);
  expect(closeVideo).not.toHaveBeenCalled();
});

it("keeps a queued None when the earlier LUT request fails", async () => {
  let reject!: (reason: Error) => void;
  vi.mocked(listVideoLuts).mockResolvedValue([{ id: "a", fileName: "Look.cube" }]);
  vi.mocked(updateVideo).mockImplementation(async (_, action) => {
    if (action && "setLut" in action && action.setLut) return new Promise((_, fail) => { reject = fail; });
    return ended;
  });
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  await act(async () => container.querySelector<HTMLButtonElement>(".video-lut-trigger")!.click());
  const rows = container.querySelectorAll<HTMLLabelElement>(".video-luts label");
  await act(async () => rows[1].click());
  await act(async () => rows[0].click());
  await act(async () => reject(Error("Superseded")));
  expect(updateVideo).toHaveBeenCalledWith(7, { setLut: null });
  expect(container.querySelector("[role=alert]")).toBeNull();
  expect(closeVideo).not.toHaveBeenCalled();
});
