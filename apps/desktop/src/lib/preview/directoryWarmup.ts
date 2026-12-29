// The single photo loupe and sequential directory worker share one WebView.
// Wait only at dispatch, without cancelling existing thumbnail subscribers.
let pending: Promise<void> | undefined;

export function holdDirectoryWarmup() {
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  pending = wait;
  const resume = () => {
    window.clearTimeout(timeout);
    if (pending === wait) pending = undefined;
    release();
  };
  // A failed or very slow Full must not stall the rest of the directory.
  const timeout = window.setTimeout(resume, 500);
  return resume;
}

export function directoryWarmupDelay() {
  return pending;
}
