// @vitest-environment jsdom
import { expect, it, vi } from "vitest";
import { activatePerfProbe, findMark, perfMark } from "./perfProbe";
import { exerciseVideoPlayback } from "./videoPlayback";

it("requires muted playback, pause, seek, advancement and release of the same session", () => {
  document.body.innerHTML = `<div class="loupe--gallery-video">
    <button class="video-play"></button>
    <input type="range" max="5999" class="video-seek">
  </div>`;
  const play = vi.fn();
  const escape = vi.fn();
  document.querySelector("button")!.onclick = play;
  window.addEventListener("keydown", escape);
  activatePerfProbe();
  const name = "playback.y4m";
  const stop = exerciseVideoPlayback(name);
  const poll = (positionMs: number, paused: boolean, id = 5, muted = true) =>
    perfMark("video:poll", { id, name, muted, positionMs, paused });
  try {
    poll(250, false, 4, false);
    expect(play).not.toHaveBeenCalled();
    poll(250, false);
    poll(270, true);
    expect(document.querySelector("input")!.valueAsNumber).not.toBe(3000);
    poll(270, true);
    expect(document.querySelector("input")!.valueAsNumber).toBe(3000);
    poll(3000, true, 4);
    expect(play).toHaveBeenCalledTimes(1);
    poll(3000, true);
    expect(play).toHaveBeenCalledTimes(2);
    poll(3000, false);
    expect(escape).not.toHaveBeenCalled();
    poll(3200, false);
    expect(escape.mock.calls[0][0].key).toBe("Escape");
    perfMark("video:released", { id: 4 });
    expect(findMark("video:closed")).toBeUndefined();
    perfMark("video:released", { id: 5 });
    expect(findMark("video:closed")?.detail?.assetName).toBe(name);
  } finally {
    stop();
    window.removeEventListener("keydown", escape);
    document.body.replaceChildren();
  }
});
