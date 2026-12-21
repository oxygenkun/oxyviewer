// @vitest-environment jsdom
import { act } from "react";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, beforeEach, expect, it, vi } from "vitest";
import { VideoLoupe } from "./VideoLoupe";
import { closeVideo, updateVideo } from "@/lib/api";
import type { VideoState } from "@/generated/contracts";

vi.mock("@/lib/api", () => ({ updateVideo: vi.fn(), closeVideo: vi.fn() }));

const ended: VideoState = {
  name: "local.mkv", width: 3840, height: 2160,
  positionMs: 4900, durationMs: 5000, hardware: true, hdr: true,
  muted: true, paused: true, ended: true,
};
let root: Root;
let container: HTMLDivElement;
const back = vi.fn();

beforeEach(() => {
  vi.clearAllMocks();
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
  vi.unstubAllGlobals();
  vi.useRealTimers();
});

it("attaches once, polls state only, and seeks before replay", async () => {
  await act(async () => root.render(<VideoLoupe videoId={7} t={key => key} onBack={back} />));
  expect(updateVideo).toHaveBeenCalledWith(7, undefined, [0, window.innerHeight, 0, 0]);
  expect(container.textContent).toContain("3840 × 2160");
  expect(container.textContent).toContain("HDR → SDR");
  expect(container.querySelector("video,canvas,img")).toBeNull();
  await act(async () => { await vi.advanceTimersByTimeAsync(100); });
  expect(updateVideo).toHaveBeenLastCalledWith(7, undefined, undefined);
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
