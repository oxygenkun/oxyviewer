import { onPerfMark, perfMark } from "./perfProbe";

// Drive the actual gallery controls. Advance only on native status polls,
// since moving the slider also updates the displayed time optimistically.
export function exerciseVideoPlayback(assetName: string) {
  let phase: "play" | "pause" | "paused" | "seek" | "resume" | "close" = "play";
  let session: number | undefined;
  const target = 3000;
  return onPerfMark(({ name, detail }) => {
    if (!detail || typeof detail.id !== "number") return;
    if (session !== undefined && session !== detail.id) return;
    if (name === "video:released" && phase === "close") {
      perfMark("video:closed", { assetName });
      return;
    }
    if (name !== "video:poll" || detail.name !== assetName || !detail.muted || detail.ended) return;
    const position = Number(detail.positionMs);
    const stage = document.querySelector(".loupe--gallery-video");
    const play = stage?.querySelector<HTMLButtonElement>(".video-play:enabled");
    const slider = stage?.querySelector<HTMLInputElement>(".video-seek:enabled");
    if (!play || !slider) return;
    if (phase === "play" && !detail.paused && position >= 150 && position < 2000) {
      session = detail.id;
      phase = "pause";
      play.click();
    } else if (phase === "pause" && detail.paused && position < 2500) {
      // The API emits a poll before React commits it. Seeking immediately
      // would invalidate the very poll that updates the play button.
      phase = "paused";
    } else if (phase === "paused" && detail.paused && position < 2500) {
      phase = "seek";
      slider.valueAsNumber = target;
      slider.dispatchEvent(new Event("input", { bubbles: true }));
    } else if (phase === "seek" && detail.paused && Math.abs(position - target) < 100) {
      phase = "resume";
      play.click();
    } else if (phase === "resume" && !detail.paused && position >= target + 150) {
      phase = "close";
      window.dispatchEvent(new KeyboardEvent("keydown", { key: "Escape", code: "Escape", cancelable: true }));
    }
  });
}
