import { onPerfMark } from "./perfProbe";

function intervals(gaps: number[]) {
  if (!gaps.length) return { count: 0, p50Ms: null, p95Ms: null, maxMs: null };
  gaps.sort((a, b) => a - b);
  const percentile = (fraction: number) => gaps[Math.ceil(fraction * gaps.length) - 1];
  return { count: gaps.length, p50Ms: percentile(0.5), p95Ms: percentile(0.95), maxMs: gaps.at(-1) };
}

/** Only for bounded folder replays. Record callback gaps without emitting a mark per frame. */
export function observeFolderFrames() {
  const loading: number[] = [];
  const warm: number[] = [];
  let current = loading;
  let last: number | undefined;
  let peakRetiringUrls = 0;
  let peakRetiringBytes = 0;
  let longestClearMs: number | null = null;
  let longestRevokeMs: number | null = null;
  const frame = () => {
    const now = performance.now();
    if (last !== undefined) current.push(now - last);
    last = now;
    handle = requestAnimationFrame(frame);
  };
  let handle = requestAnimationFrame(frame);
  const unsubscribe = onPerfMark(({ name, detail }) => {
    // Include the gap spanning the first hot jump in the warm sample.
    if (name === "folder-thumbnails:warmed") current = warm;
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
