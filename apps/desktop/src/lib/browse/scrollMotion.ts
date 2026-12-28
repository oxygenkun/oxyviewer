import { SCROLL_MOTION } from "@/generated/contracts";

type Speed = typeof SCROLL_MOTION.rules[number]["speed"];

/** Sample the virtualizer's own offset callback before it renders the new rows. */
export class ScrollMotion {
  private at = performance.now();
  private backward = false;
  private extent?: number;
  speed?: Speed;

  observe(delta: number | undefined, extent: number, now: number) {
    const resized = this.extent !== undefined && extent !== this.extent;
    this.extent = extent;
    if (delta === undefined || resized || !(extent > 0) || !Number.isFinite(delta)) {
      this.at = now;
      this.speed = undefined;
      return;
    }
    if (!delta) return;
    const elapsed = now - this.at;
    const backward = delta < 0;
    const sustain = elapsed < SCROLL_MOTION.idleMs && this.backward === backward && this.speed === "fast";
    const screens = Math.abs(delta) / extent;
    this.speed = SCROLL_MOTION.rules.find(rule =>
      screens >= rule.screens && screens * 1000 >= (sustain ? rule.sustain : rule.enter) * elapsed,
    )?.speed;
    this.at = now;
    this.backward = backward;
  }
}
