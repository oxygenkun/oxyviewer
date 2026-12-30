// The single photo loupe and sequential directory worker share one WebView.
// Wait only at dispatch, without cancelling existing thumbnail subscribers.
let pending: { wait: Promise<void>; owner: symbol; resume: () => void } | undefined;

function pause(owner: symbol) {
  let release!: () => void;
  const wait = new Promise<void>(resolve => { release = resolve; });
  const resume = () => {
    window.clearTimeout(timeout);
    if (pending?.wait === wait) pending = undefined;
    release();
  };
  // A failed or very slow Full must not stall the rest of the directory.
  const timeout = window.setTimeout(resume, 500);
  return { wait, owner, resume };
}

export function holdDirectoryWarmup() {
  const owner = Symbol();
  if (pending) pending.owner = owner;
  else pending = pause(owner);
  // A layout cleanup can immediately install another zoom hold. Keep the
  // same waiter and deadline until that layout has finished.
  return () => queueMicrotask(() => {
    if (pending?.owner === owner) pending.resume();
  });
}

export function directoryWarmupDelay() {
  return pending?.wait;
}
