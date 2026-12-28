import { perfMark } from "./perfProbe";

// Use the normal shortcuts and pixel-scroll handler. A synthetic pointer does
// not have an active OS pointer ID, so it cannot acquire pointer capture.
export function pressLoupeKey(key: "0" | "1") {
  if (window.dispatchEvent(new KeyboardEvent("keydown", { key, bubbles: true, cancelable: true }))) {
    throw new Error(`Loupe shortcut ${key} was ignored`);
  }
}

export async function checkLoupePan(render: HTMLElement, stage: HTMLElement, selection: number, signal: AbortSignal) {
  const start = render.getBoundingClientRect();
  const bounds = stage.getBoundingClientRect();
  const maxX = (start.width - bounds.width) / 2;
  const maxY = (start.height - bounds.height) / 2;
  if (maxX <= 1 || maxY <= 1) throw new Error("Pan check requires a photo larger than the stage on both axes");
  const scroll = (deltaX: number, deltaY: number) => {
    if (stage.dispatchEvent(new WheelEvent("wheel", { deltaX, deltaY, bubbles: true, cancelable: true }))) {
      throw new Error("Loupe scroll was ignored");
    }
  };
  const asset = render.dataset.assetId;
  const step = async (name: string, x: number, y: number, move: () => void) => {
    signal.throwIfAborted();
    const begin = performance.now();
    move();
    const dispatchMs = performance.now() - begin;
    let frames = 0;
    let firstFrameMs = 0;
    for (;;) {
      await new Promise<void>(resolve => requestAnimationFrame(() => resolve()));
      frames++;
      if (frames === 1) firstFrameMs = performance.now() - begin;
      signal.throwIfAborted();
      if (!render.isConnected || render.dataset.assetId !== asset) throw new Error("Stale pan target");
      const box = render.getBoundingClientRect();
      const dx = box.left + box.width / 2 - (bounds.left + bounds.width / 2);
      const dy = box.top + box.height / 2 - (bounds.top + bounds.height / 2);
      const fit = name === "fit";
      const size = fit ? box.width > 0 && box.height > 0 && box.width <= bounds.width && box.height <= bounds.height
        : Math.abs(box.width - start.width) <= 1 && Math.abs(box.height - start.height) <= 1;
      const correct = size && render.dataset.fullReady === "true" && Math.abs(dx - x) <= 1 && Math.abs(dy - y) <= 1;
      const elapsed = performance.now() - begin;
      if (!correct && elapsed < 1000) continue;
      perfMark(`zoom:${name}`, { selection, elapsed, dispatchMs, firstFrameMs, frames,
        dx, dy, x, y, width: box.width, height: box.height, correct });
      if (!correct) throw new Error(`Wrong ${name} position or size on selection ${selection}: ${dx}, ${dy}`);
      return;
    }
  };
  await step("corner", maxX, maxY, () => scroll(-start.width, -start.height));
  await step("reverse", -maxX, -maxY, () => scroll(start.width, start.height));
  await step("center", 0, 0, () => scroll(-maxX, -maxY));
  await step("fit", 0, 0, () => pressLoupeKey("0"));
  await step("again", 0, 0, () => pressLoupeKey("1"));
}
