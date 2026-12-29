import { onPerfMark } from "./perfProbe";

function intervals(times: number[]) {
  const gaps = times.slice(1).map((end, i) => end - times[i]);
  let peak = 0;
  for (let i = 1; i < gaps.length; i++) {
    if (gaps[i] > gaps[peak]) peak = i;
  }
  gaps.sort((a, b) => a - b);
  const percentile = (fraction: number) => gaps[Math.ceil(fraction * gaps.length) - 1] ?? null;
  const over = (ms: number) => gaps.reduce((count, gap) => gap > ms ? count + 1 : count, 0);
  return {
    count: gaps.length, p50Ms: percentile(0.5), p95Ms: percentile(0.95), maxMs: gaps.at(-1) ?? null,
    longest: gaps.length ? { startMs: times[peak], endMs: times[peak + 1] } : null,
    overTwoFrames60Hz: over(2000 / 60), overTwoFrames120Hz: over(2000 / 120), over50Ms: over(50),
  };
}

/** Only for bounded folder replays. Record callback gaps without emitting a mark per frame. */
export function observeFolderFrames() {
  const loading: number[] = [];
  const warm: number[] = [];
  let current = loading;
  let peakRetiringUrls = 0;
  let peakRetiringBytes = 0;
  let longestClearMs: number | null = null;
  let longestRevokeMs: number | null = null;
  const frame = () => {
    current.push(performance.now());
    handle = requestAnimationFrame(frame);
  };
  let handle = requestAnimationFrame(frame);
  const unsubscribe = onPerfMark(({ name, detail }) => {
    // Include the gap spanning the first hot jump in the warm sample.
    if (name === "folder-thumbnails:warmed" && current === loading) {
      const last = loading.at(-1);
      if (last !== undefined) warm.push(last);
      current = warm;
    }
    // Exclude the native publication grace period from callback intervals.
    if (name === "folder-switch:settling") cancelAnimationFrame(handle);
    if (name === "thumbnail:cleared") {
      longestClearMs = Math.max(longestClearMs ?? 0, Number(detail?.elapsedMs));
    }
    if (name === "thumbnail:retired") {
      peakRetiringUrls = Math.max(peakRetiringUrls, Number(detail?.retiringUrls));
      peakRetiringBytes = Math.max(peakRetiringBytes, Number(detail?.retiringBytes));
    }
    if (name === "thumbnail:revoke-slice") {
      longestRevokeMs = Math.max(longestRevokeMs ?? 0, Number(detail?.elapsedMs));
    }
  });
  const stop = () => {
    cancelAnimationFrame(handle);
    unsubscribe();
  };
  return {
    stop,
    report() {
      stop();
      return {
        loading: intervals(loading), warm: intervals(warm),
        peakRetiringUrls, peakRetiringBytes, longestClearMs, longestRevokeMs,
      };
    },
  };
}
